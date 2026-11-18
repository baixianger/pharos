//go:build darwin || linux

package main

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/yetone/magpie/internal/sessions"
)

func TestRequestCannotChangeScopeOrVersion(t *testing.T) {
	for _, input := range []string{`{"payloadVersion":2,"limit":1}`, `{"payloadVersion":1,"limit":0}`, `{"payloadVersion":1,"limit":2001}`, `{"payloadVersion":1,"limit":1,"agents":["other"]}`, `{"payloadVersion":1,"limit":1} {}`, strings.Repeat(" ", 8193)} {
		if _, err := decodeRequest(strings.NewReader(input)); err == nil {
			t.Errorf("accepted invalid request")
		}
	}
	if got, err := decodeRequest(strings.NewReader(`{"payloadVersion":1,"limit":2000}`)); err != nil || got.Limit != 2000 {
		t.Fatal("valid bounded request rejected")
	}
}

func TestReadOnlyHistoryHasNoInventedResumeOrTime(t *testing.T) {
	rows, err := project([]sessions.Session{{Agent: "cursor", ID: "editor-history", ReadOnly: true, Resume: "unsafe upstream resume", Title: strings.Repeat("界", 120)}})
	if err != nil || len(rows) != 1 {
		t.Fatal("metadata missing")
	}
	if rows[0].Resume != nil || rows[0].UpdatedAt != nil || !rows[0].ReadOnly || len([]rune(rows[0].Title)) != 96 {
		t.Fatal("invented capability/time or invalid title boundary")
	}
	if _, err := project([]sessions.Session{{Agent: "unsupported", ID: "id"}}); err == nil {
		t.Fatal("scope escaped")
	}
}

func TestNativeResumeAndTimestampArePreserved(t *testing.T) {
	when := time.Date(2026, 11, 18, 12, 0, 0, 123, time.UTC)
	rows, err := project([]sessions.Session{{Agent: "opencode", ID: "native", Last: when, Resume: "opencode --session native"}})
	if err != nil || *rows[0].Resume != "opencode --session native" || *rows[0].UpdatedAt != when.Format(time.RFC3339Nano) || rows[0].Tokens != nil {
		t.Fatal("native metadata altered or zero usage invented")
	}
}

func TestPrivatePortablePreparationPreservesNativeEnvironment(t *testing.T) {
	beforeHome, beforeXDG := os.Getenv("HOME"), os.Getenv("XDG_CONFIG_HOME")
	root := t.TempDir()
	profile := filepath.Join(root, "profile")
	source := filepath.Join(root, "source")
	if err := os.WriteFile(source, []byte("owned fixture executable"), 0700); err != nil {
		t.Fatal(err)
	}
	worker, err := prepare(profile, source)
	if err != nil {
		t.Fatal(err)
	}
	if again, err := prepare(profile, source); err != nil || again != worker {
		t.Fatal("restart does not reuse verified executable")
	}
	policy := filepath.Join(filepath.Dir(worker), "data/settings.json")
	data, err := os.ReadFile(policy)
	if err != nil {
		t.Fatal(err)
	}
	var value map[string]any
	if json.Unmarshal(data, &value) != nil || value["noAccountDiscovery"] != true {
		t.Fatal("account reads not disabled")
	}
	if beforeHome != os.Getenv("HOME") || beforeXDG != os.Getenv("XDG_CONFIG_HOME") {
		t.Fatal("native roots changed")
	}
	if err := os.WriteFile(policy, []byte("unrelated configuration"), 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := prepare(profile, source); err == nil {
		t.Fatal("overwrote unexpected policy")
	}
	after, _ := os.ReadFile(policy)
	if !bytes.Equal(after, []byte("unrelated configuration")) {
		t.Fatal("changed unrelated policy")
	}
}

func TestRejectSharedProfileAndTamperedExecutable(t *testing.T) {
	root := t.TempDir()
	source := filepath.Join(root, "source")
	if err := os.WriteFile(source, []byte("fixture"), 0700); err != nil {
		t.Fatal(err)
	}
	shared := filepath.Join(root, "shared")
	if os.Mkdir(shared, 0755) != nil {
		t.Fatal("mkdir")
	}
	if os.Chmod(shared, 0755) != nil {
		t.Fatal("chmod")
	}
	if _, err := prepare(shared, source); err == nil {
		t.Fatal("accepted shared profile")
	}
	worker, err := prepare(filepath.Join(root, "private"), source)
	if err != nil {
		t.Fatal(err)
	}
	if os.WriteFile(worker, []byte("tampered"), 0700) != nil {
		t.Fatal("fixture write")
	}
	if _, err := prepare(filepath.Join(root, "private"), source); err == nil {
		t.Fatal("accepted tampered executable")
	}
}
