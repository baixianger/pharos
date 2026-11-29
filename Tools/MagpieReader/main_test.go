//go:build darwin || linux

package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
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

func TestRequestV2IsBoundedAndV1RemainsAccepted(t *testing.T) {
	if got, err := decodeRequest(strings.NewReader(`{"payloadVersion":2,"limit":100000}`)); err != nil || got.PayloadVersion != 2 {
		t.Fatal("v2 request rejected")
	}
	for _, input := range []string{`{"payloadVersion":2,"limit":2000}`, `{"payloadVersion":2,"limit":100001}`, `{"payloadVersion":2,"limit":100000,"other":true}`} {
		if _, err := decodeRequest(strings.NewReader(input)); err == nil {
			t.Fatal("unbounded or unsupported v2 request accepted")
		}
	}
}

func TestPharosV2FramesEnumerateBeyond2000AndCarryDigest(t *testing.T) {
	rows := make([]row, 2501)
	updated := "2026-11-18T12:00:00Z"
	for i := range rows {
		rows[i] = row{Agent: "codex", NativeID: fmt.Sprintf("session-%d", i), SourcePath: "/fixture", UpdatedAt: &updated}
	}
	var out bytes.Buffer
	if err := writeV2(&out, rows, false); err != nil {
		t.Fatal(err)
	}
	if path := os.Getenv("PHAROS_TEST_V2_FIXTURE"); path != "" {
		if err := os.WriteFile(path, out.Bytes(), 0600); err != nil {
			t.Fatal(err)
		}
	}
	lines := bytes.Split(bytes.TrimSuffix(out.Bytes(), []byte("\n")), []byte("\n"))
	if len(lines) != 28 {
		t.Fatalf("unexpected frame count: %d", len(lines))
	}
	digest := sha256.New()
	count := 0
	for i, line := range lines[1 : len(lines)-1] {
		if len(line)+1 > v2MaxFrame {
			t.Fatal("page exceeds frame limit")
		}
		var page struct {
			Type     string `json:"type"`
			Sequence int    `json:"sequence"`
			Sessions []row  `json:"sessions"`
		}
		if json.Unmarshal(line, &page) != nil || page.Type != "page" || page.Sequence != i {
			t.Fatal("invalid page")
		}
		count += len(page.Sessions)
		digest.Write(append(append([]byte(nil), line...), '\n'))
	}
	var end struct {
		Count     int    `json:"count"`
		Pages     int    `json:"pages"`
		SHA       string `json:"sha256"`
		Truncated bool   `json:"truncated"`
	}
	if json.Unmarshal(lines[len(lines)-1], &end) != nil || end.Count != 2501 || end.Pages != 26 || count != 2501 || end.SHA != hex.EncodeToString(digest.Sum(nil)) || end.Truncated {
		t.Fatal("terminal digest or count mismatch")
	}
}

func TestPharosV2OversizeRowYieldsExplicitPartial(t *testing.T) {
	var out bytes.Buffer
	if err := writeV2(&out, []row{{Agent: "codex", NativeID: strings.Repeat("x", v2MaxFrame), SourcePath: "/fixture"}}, false); err != nil {
		t.Fatal(err)
	}
	lines := bytes.Split(bytes.TrimSuffix(out.Bytes(), []byte("\n")), []byte("\n"))
	var end struct {
		Count     int  `json:"count"`
		Truncated bool `json:"truncated"`
	}
	if len(lines) != 2 || json.Unmarshal(lines[1], &end) != nil || !end.Truncated || end.Count != 0 {
		t.Fatal("oversize row was not explicitly partial")
	}
}

func TestPharosV2TotalBoundIsExplicitPartial(t *testing.T) {
	rows := make([]row, 200)
	for i := range rows {
		rows[i] = row{Agent: "codex", NativeID: fmt.Sprintf("id-%d", i), SourcePath: strings.Repeat("x", 200)}
	}
	var out bytes.Buffer
	if err := writeV2WithLimit(&out, rows, false, 2048); err != nil {
		t.Fatal(err)
	}
	lines := bytes.Split(bytes.TrimSuffix(out.Bytes(), []byte("\n")), []byte("\n"))
	var end struct {
		Count     int  `json:"count"`
		Truncated bool `json:"truncated"`
	}
	if out.Len() > 2048 || json.Unmarshal(lines[len(lines)-1], &end) != nil || !end.Truncated || end.Count >= len(rows) {
		t.Fatal("total limit was not explicit")
	}
}

type shortWriter struct{}

func (shortWriter) Write(p []byte) (int, error) { return len(p) / 2, nil }

func TestPharosV2RejectsShortWrite(t *testing.T) {
	if err := writeV2(shortWriter{}, nil, false); err == nil {
		t.Fatal("short output was treated as success")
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
