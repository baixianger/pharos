package sessions

// This overlay only adapts storage access and the callable entry point.
// Native formats, identities, deduplication and parsing remain upstream's.
import (
	"database/sql"
	"net/url"
	"os"
	"path/filepath"
	"sync"

	"github.com/yetone/magpie/internal/catalog"
	"github.com/yetone/magpie/internal/settings"
)

// Checked by the one build-time insertion at openAppStore. This flag and
// cursorReadInPlace are set before the single reader goroutine starts.
var pharosSnapshotOnly bool
var pharosCopies = map[string]string{}
var pharosCopyCleanup []func()
var pharosCopiesMu sync.Mutex

// Codex's existing catalog/provider/resume readers open mode=ro directly.
// Keep their queries intact while ensuring a live WAL is read from one
// private snapshot per source, or immutable when there is no WAL.
func pharosOpenSQLite(driver, dsn string) (*sql.DB, error) {
	u, err := url.Parse(dsn)
	if !pharosSnapshotOnly || err != nil || driver != "sqlite" || u.Scheme != "file" || u.Query().Get("mode") != "ro" {
		return sql.Open(driver, dsn)
	}
	path := u.Path
	if wal, err := os.Stat(path + "-wal"); err != nil || wal.Size() == 0 {
		query := u.Query()
		query.Del("mode")
		query.Set("immutable", "1")
		u.RawQuery = query.Encode()
		return sql.Open(driver, u.String())
	}
	pharosCopiesMu.Lock()
	defer pharosCopiesMu.Unlock()
	copy, ok := pharosCopies[path]
	if !ok {
		db, tmp, err := snapshotCursorStore(path, openSQLite)
		if err != nil {
			return nil, err
		}
		db.Close()
		copy = filepath.Join(tmp, "store.db")
		pharosCopies[path] = copy
		pharosCopyCleanup = append(pharosCopyCleanup, func() { os.RemoveAll(tmp) })
	}
	u.Path = copy
	return sql.Open(driver, u.String())
}

func pharosCloseSnapshots() {
	pharosCopiesMu.Lock()
	defer pharosCopiesMu.Unlock()
	for _, done := range pharosCopyCleanup {
		done()
	}
	pharosCopies = map[string]string{}
	pharosCopyCleanup = nil
}

func PharosReadOnlyList(limit int) []Session {
	pharosSnapshotOnly = true
	cursorReadInPlace = false
	defer pharosCloseSnapshots()
	PriceOf = func(settings.Settings, string) (catalog.Price, bool) { return catalog.Price{}, false }
	// Skip ListUnless's provider usage aliases/catalog: metadata needs neither
	// provider names nor account discovery. The existing listing/cache remains.
	return listSessions(limit)
}

// PharosReadOnlySnapshot invokes the upstream listing once with the caller's
// explicit safety ceiling; it does not imply provider health or completeness.
func PharosReadOnlySnapshot(limit int) []Session {
	return PharosReadOnlyList(limit)
}
