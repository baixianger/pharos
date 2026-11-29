//go:build darwin || linux

// Pharos's private metadata IPC adapter. Native parsing is the pinned Magpie
// library; this entry point never runs the Magpie CLI's startup/migrations.
package main

import (
	"bytes"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"
	"syscall"
	"time"

	"github.com/yetone/magpie/internal/appdir"
	"github.com/yetone/magpie/internal/sessions"
	"github.com/yetone/magpie/internal/settings"
)

const revision = "88b65d7584a542222dd6314298a467375c6823af"

var agents = []string{"claude", "codex", "dsh", "cursor", "agy", "antigravity", "opencode"}

type request struct {
	PayloadVersion int `json:"payloadVersion"`
	Limit          int `json:"limit"`
}

const v2MaxRows = 100000
const v2MaxFrame = 256 * 1024
const v2MaxOutput = 64 * 1024 * 1024

type row struct {
	Agent      string  `json:"agent"`
	NativeID   string  `json:"nativeId"`
	Workspace  string  `json:"workspacePath"`
	Title      string  `json:"title"`
	UpdatedAt  *string `json:"updatedAt"`
	Resume     *string `json:"resumeCommand"`
	ReadOnly   bool    `json:"readOnly"`
	SourcePath string  `json:"sourcePath"`
	Tokens     *uint64 `json:"tokensUsed,omitempty"`
}

func main() {
	if err := run(); err != nil {
		// Do not echo decoder input, native records, paths or provider errors.
		fmt.Fprintln(os.Stderr, "pharos magpie reader: unavailable")
		os.Exit(1)
	}
}

func run() error {
	if len(os.Args) == 2 {
		switch os.Args[1] {
		case "--help", "-h":
			fmt.Println("pharos-magpie-reader: private Pharos metadata IPC adapter")
			fmt.Println("Usage: pharos-magpie-reader --profile /absolute/private/profile")
			fmt.Println(`Read one JSON request from stdin: {"payloadVersion":1,"limit":5}`)
			fmt.Println(`Quota mode: --quota-profile /absolute/private/profile; stdin: {"payloadVersion":1,"refresh":false}`)
			fmt.Println("--version prints upstream provenance; no profile or provider data is read by help/version.")
			return nil
		case "--version", "-V":
			fmt.Println("pharos-magpie-reader (Magpie " + revision + ")")
			return nil
		}
	}
	if len(os.Args) == 3 && os.Args[1] == "--quota-profile" {
		return quotaBootstrap(os.Args[2])
	}
	if len(os.Args) == 2 && os.Args[1] == "--quota-worker" {
		return quotaWorker()
	}
	if err := os.Setenv("MAGPIE_NO_ACCOUNTS", "1"); err != nil {
		return err
	}
	if len(os.Args) == 3 && os.Args[1] == "--profile" {
		exe, err := os.Executable()
		if err != nil {
			return err
		}
		worker, err := prepare(os.Args[2], exe)
		if err != nil {
			return err
		}
		// Replace this owned process, retaining its PID and pipes. Killing a
		// timed-out request cannot leave a child reader running independently.
		return syscall.Exec(worker, []string{worker, "--worker"}, os.Environ())
	}
	if len(os.Args) != 2 || os.Args[1] != "--worker" {
		return errors.New("invalid invocation")
	}
	input, err := decodeRequest(os.Stdin)
	if err != nil {
		return err
	}
	if _, err := appdir.CheckEnv(); err != nil {
		return err
	}
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	expected := filepath.Join(filepath.Dir(exe), "data")
	// Use the supported executable-relative portable mode, never the
	// upstream test-only resolver or an override of HOME/native XDG roots.
	if appdir.Config() != expected || !settings.AccountDiscoveryOff() {
		return errors.New("profile isolation failed")
	}
	policy, err := os.ReadFile(filepath.Join(expected, "settings.json"))
	if err != nil {
		return err
	}
	if !bytes.Equal(policy, policyBytes()) {
		return errors.New("profile policy changed")
	}
	// Upstream snapshot cleanup must never sweep installed Magpie's temp
	// files. This private temporary root changes no native HOME/XDG source.
	tmp := filepath.Join(expected, "tmp")
	if err := privateDir(tmp); err != nil {
		return err
	}
	if err := os.Setenv("TMPDIR", tmp); err != nil {
		return err
	}
	var listed []sessions.Session
	if input.PayloadVersion == 2 {
		listed = sessions.PharosReadOnlySnapshot(input.Limit + 1)
	} else {
		listed = sessions.PharosReadOnlyList(input.Limit + 1)
	}
	defer sessions.Saved()
	truncated := len(listed) > input.Limit
	if truncated {
		listed = listed[:input.Limit]
	}
	if input.PayloadVersion == 2 {
		rows, capped, err := projectV2(listed)
		if err != nil {
			return err
		}
		return writeV2(os.Stdout, rows, truncated || capped)
	}
	rows, err := project(listed)
	if err != nil {
		return err
	}
	return json.NewEncoder(os.Stdout).Encode(map[string]any{
		"payloadVersion": 1, "upstreamRevision": revision,
		"sampledAt": time.Now().UTC().Format(time.RFC3339Nano), "agents": agents,
		"sourceCompleteness": "unknown", "reason": "upstream_listing_does_not_report_provider_health",
		"truncated": truncated, "sessions": rows,
	})
}

// Bound the projected data before holding both upstream and wire metadata in
// memory. Each row is serialized once to account for JSON escaping.
func projectV2(listed []sessions.Session) ([]row, bool, error) {
	rows := make([]row, 0, min(len(listed), v2MaxRows))
	size := 0
	for i := range listed {
		projected, err := project(listed[i : i+1])
		if err != nil {
			return nil, false, err
		}
		encoded, err := json.Marshal(projected[0])
		if err != nil {
			return nil, false, err
		}
		if len(encoded) > v2MaxFrame-1024 || size+len(encoded) > v2MaxOutput-1024*1024 {
			return rows, true, nil
		}
		size += len(encoded)
		rows = append(rows, projected[0])
	}
	return rows, false, nil
}

func decodeRequest(reader io.Reader) (request, error) {
	var input request
	data, err := io.ReadAll(io.LimitReader(reader, 8193))
	if err != nil {
		return input, err
	}
	if len(data) > 8192 {
		return input, errors.New("request too large")
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&input); err != nil {
		return input, err
	}
	if decoder.Decode(new(any)) != io.EOF || !((input.PayloadVersion == 1 && input.Limit >= 1 && input.Limit <= 2000) || (input.PayloadVersion == 2 && input.Limit == v2MaxRows)) {
		return input, errors.New("invalid request")
	}
	return input, nil
}

// Each digest covers the exact serialized page frames including their newline.
// The snapshot is fully gathered before any frame is emitted.
func writeV2(output io.Writer, rows []row, truncated bool) error {
	return writeV2WithLimit(output, rows, truncated, v2MaxOutput)
}

func writeV2WithLimit(output io.Writer, rows []row, truncated bool, maxOutput int) error {
	var nonce [16]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		return err
	}
	id := hex.EncodeToString(nonce[:])
	write := func(value any) ([]byte, error) {
		data, err := json.Marshal(value)
		if err != nil {
			return nil, err
		}
		return append(data, '\n'), nil
	}
	writeFrame := func(frame []byte) error {
		n, err := output.Write(frame)
		if err != nil {
			return err
		}
		if n != len(frame) {
			return io.ErrShortWrite
		}
		return nil
	}
	header, err := write(map[string]any{"type": "header", "payloadVersion": 2, "upstreamRevision": revision, "snapshotId": id, "sampledAt": time.Now().UTC().Format(time.RFC3339Nano), "agents": agents, "sourceCompleteness": "unknown", "reason": "upstream_listing_does_not_report_provider_health"})
	if err != nil {
		return err
	}
	if err = writeFrame(header); err != nil {
		return err
	}
	total := len(header)
	pages := 0
	sent := 0
	digest := sha256.New()
	for sent < len(rows) {
		end := min(sent+100, len(rows))
		var frame []byte
		for {
			frame, err = write(map[string]any{"type": "page", "snapshotId": id, "sequence": pages, "sessions": rows[sent:end]})
			if err != nil {
				return err
			}
			if len(frame) <= v2MaxFrame {
				break
			}
			if end == sent+1 {
				truncated = true
				end = sent
				break
			}
			end = sent + (end-sent)/2
		}
		// Reserve room for the terminal frame so a bounded result is explicit.
		if end == sent || total+len(frame)+1024 > maxOutput {
			truncated = true
			break
		}
		if err = writeFrame(frame); err != nil {
			return err
		}
		_, _ = digest.Write(frame)
		total += len(frame)
		sent = end
		pages++
	}
	end, err := write(map[string]any{"type": "end", "snapshotId": id, "pages": pages, "count": sent, "sha256": hex.EncodeToString(digest.Sum(nil)), "truncated": truncated})
	if err != nil {
		return err
	}
	return writeFrame(end)
}

func project(listed []sessions.Session) ([]row, error) {
	rows := make([]row, 0, len(listed))
	for _, session := range listed {
		if !slices.Contains(agents, session.Agent) || session.ID == "" {
			return nil, errors.New("scope mismatch")
		}
		title := []rune(session.Title)
		if len(title) > 96 {
			title = title[:96]
		}
		item := row{Agent: session.Agent, NativeID: session.ID, Workspace: session.Cwd, Title: string(title), ReadOnly: session.ReadOnly, SourcePath: session.Path}
		if !session.Last.IsZero() {
			value := session.Last.UTC().Format(time.RFC3339Nano)
			item.UpdatedAt = &value
		}
		if !session.ReadOnly && session.Resume != "" {
			value := session.Resume
			item.Resume = &value
		}
		if spent := session.Spent(); spent > 0 {
			value := uint64(spent)
			item.Tokens = &value
		}
		rows = append(rows, item)
	}
	return rows, nil
}

func policyBytes() []byte {
	allowed := map[string]bool{}
	for _, agent := range agents {
		allowed[agent] = true
	}
	data, err := json.Marshal(settings.Settings{NoAccountDiscovery: true, NoStats: true, SessionReads: &settings.SessionReads{Asked: true, Agents: allowed}})
	if err != nil {
		panic("fixed policy cannot be encoded")
	}
	return data
}

func privateDir(path string) error {
	if err := os.MkdirAll(path, 0700); err != nil {
		return err
	}
	info, err := os.Lstat(path)
	if err != nil {
		return err
	}
	if !info.IsDir() || info.Mode().Perm()&0077 != 0 {
		return errors.New("profile must be a private real directory")
	}
	return nil
}

func digest(path string) (string, error) {
	file, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer file.Close()
	hash := sha256.New()
	if _, err := io.Copy(hash, file); err != nil {
		return "", err
	}
	return hex.EncodeToString(hash.Sum(nil)), nil
}

func prepare(profile, source string) (string, error) {
	return prepareWithPolicy(profile, source, policyBytes())
}

func prepareWithPolicy(profile, source string, expected []byte) (string, error) {
	if !filepath.IsAbs(profile) {
		return "", errors.New("absolute profile required")
	}
	if err := privateDir(profile); err != nil {
		return "", err
	}
	hash, err := digest(source)
	if err != nil {
		return "", err
	}
	root := filepath.Join(profile, hash)
	if err := privateDir(root); err != nil {
		return "", err
	}
	data := filepath.Join(root, "data")
	if err := privateDir(data); err != nil {
		return "", err
	}
	policy := filepath.Join(data, "settings.json")
	if info, err := os.Lstat(policy); err == nil && (!info.Mode().IsRegular() || info.Mode().Perm()&0077 != 0) {
		return "", errors.New("invalid policy file")
	}
	if prior, err := os.ReadFile(policy); err == nil {
		if !bytes.Equal(prior, expected) {
			return "", errors.New("refuse unrelated profile")
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return "", err
	} else {
		file, err := os.OpenFile(policy, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
		if err != nil {
			return "", err
		}
		_, writeErr := file.Write(expected)
		closeErr := file.Close()
		if writeErr != nil {
			return "", writeErr
		}
		if closeErr != nil {
			return "", closeErr
		}
	}
	worker := filepath.Join(root, "pharos-magpie-reader")
	if info, err := os.Lstat(worker); err == nil {
		if !info.Mode().IsRegular() {
			return "", errors.New("invalid cached executable")
		}
		actual, err := digest(worker)
		if err != nil || actual != hash {
			return "", errors.New("cached executable mismatch")
		}
		return worker, nil
	} else if !errors.Is(err, os.ErrNotExist) {
		return "", err
	}
	input, err := os.Open(source)
	if err != nil {
		return "", err
	}
	defer input.Close()
	output, err := os.CreateTemp(root, ".reader-")
	if err != nil {
		return "", err
	}
	_, copyErr := io.Copy(output, input)
	closeErr := output.Close()
	if copyErr != nil {
		return "", copyErr
	}
	if closeErr != nil {
		return "", closeErr
	}
	actual, err := digest(output.Name())
	if err != nil || actual != hash {
		return "", errors.New("copied executable mismatch")
	}
	if err := os.Chmod(output.Name(), 0700); err != nil {
		return "", err
	}
	if err := os.Rename(output.Name(), worker); err != nil {
		return "", err
	}
	return worker, nil
}
