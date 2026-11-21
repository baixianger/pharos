//go:build darwin || linux

// Pharos's private metadata IPC adapter. Native parsing is the pinned Magpie
// library; this entry point never runs the Magpie CLI's startup/migrations.
package main

import (
	"bytes"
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
	listed := sessions.PharosReadOnlyList(input.Limit + 1)
	defer sessions.Saved()
	truncated := len(listed) > input.Limit
	if truncated {
		listed = listed[:input.Limit]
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
	if decoder.Decode(new(any)) != io.EOF || input.PayloadVersion != 1 || input.Limit < 1 || input.Limit > 2000 {
		return input, errors.New("invalid request")
	}
	return input, nil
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
