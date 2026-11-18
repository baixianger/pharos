package sessions

import (
	"bytes"
	"database/sql"
	"os"
	"path/filepath"
	"testing"
)

func TestPharosSnapshotLeavesLiveNativeSQLiteUntouched(t *testing.T) {
	root := t.TempDir()
	tmp := filepath.Join(root, "own-tmp")
	if err := os.Mkdir(tmp, 0700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("TMPDIR", tmp)
	path := filepath.Join(root, "native.db")
	writer, err := openSQLite(path, "")
	if err != nil {
		t.Fatal(err)
	}
	defer writer.Close()
	writer.SetMaxOpenConns(1)
	if _, err := writer.Exec("PRAGMA journal_mode=WAL; CREATE TABLE fixture(value TEXT); INSERT INTO fixture VALUES ('native-metadata');"); err != nil {
		t.Fatal(err)
	}
	before := map[string][]byte{}
	for _, suffix := range []string{"", "-wal", "-shm"} {
		data, err := os.ReadFile(path + suffix)
		if err != nil {
			t.Fatal(err)
		}
		before[suffix] = data
	}
	was, copyCount := pharosSnapshotOnly, cursorCopies.Load()
	pharosSnapshotOnly = true
	t.Cleanup(func() { pharosSnapshotOnly = was })
	for _, open := range []func() (*sql.DB, func(), error){func() (*sql.DB, func(), error) { return openAppStore(path) }, func() (*sql.DB, func(), error) {
		db, err := pharosOpenSQLite("sqlite", sqliteURL(path, "mode=ro"))
		return db, func() {
			if db != nil {
				db.Close()
			}
			pharosCloseSnapshots()
		}, err
	}} {
		reader, done, err := open()
		if err != nil {
			t.Fatal(err)
		}
		var got string
		err = reader.QueryRow("SELECT value FROM fixture").Scan(&got)
		done()
		if err != nil || got != "native-metadata" {
			t.Fatal("live WAL metadata was not read")
		}
	}
	if cursorCopies.Load() <= copyCount {
		t.Fatal("did not exercise a real snapshot")
	}
	for suffix, prior := range before {
		after, err := os.ReadFile(path + suffix)
		if err != nil || !bytes.Equal(prior, after) {
			t.Fatalf("changed native database component %q", suffix)
		}
	}
	entries, err := os.ReadDir(tmp)
	if err != nil || len(entries) != 0 {
		t.Fatal("owned temporary snapshot was not closed")
	}
}
