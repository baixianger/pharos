//go:build darwin || linux

package main

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/yetone/magpie/internal/provider"
)

func TestPharosQuotaRequestScope(t *testing.T) {
	for _, input := range []string{`{"payloadVersion":2,"refresh":true}`, `{"payloadVersion":1,"provider":"other"}`, `{"payloadVersion":1} {}`, strings.Repeat(" ", 8193)} {
		if _, err := decodeQuota(strings.NewReader(input)); err == nil {
			t.Fatal("accepted invalid quota request")
		}
	}
	if request, err := decodeQuota(strings.NewReader(`{"payloadVersion":1,"refresh":true}`)); err != nil || !request.Refresh {
		t.Fatal("valid request rejected")
	}
}

func TestPharosQuotaFailureRetainsTimeButSignOutClears(t *testing.T) {
	when := time.Now().Add(-time.Hour).UTC()
	old := emptyQuota()
	old.Data = []provider.Quota{{Provider: "codex", Kind: "subscription", User: "fixture", ReadAt: &when, Windows: []provider.QuotaSpan{{Name: "5h", Used: 20}}}}
	fetch := func(_ context.Context, id string) ([]provider.Quota, error) {
		if id == "claude" {
			return nil, errors.New("native_sign_in_unavailable")
		}
		return nil, errors.New("sensitive upstream diagnostic must not escape")
	}
	result := collectQuota(context.Background(), old, fetch)
	if len(result.Data) != 1 || result.Data[0].AsOf == nil || !result.Data[0].AsOf.Equal(when) || result.Failures["codex"] != "native_quota_read_failed" {
		t.Fatal("lost retained time or exposed upstream error")
	}
	result = collectQuota(context.Background(), old, func(context.Context, string) ([]provider.Quota, error) {
		return nil, errors.New("native_sign_in_changed")
	})
	if len(result.Data) != 0 {
		t.Fatal("retained quota after account changed")
	}
}

func TestPharosQuotaCacheIsPrivateAndSurvivesNewBinary(t *testing.T) {
	path := filepath.Join(t.TempDir(), "quota-cache.json")
	report := emptyQuota()
	when := time.Now().Add(-time.Minute).UTC()
	report.Data = []provider.Quota{{Provider: "codex", ReadAt: &when}}
	if err := saveQuota(path, report); err != nil {
		t.Fatal(err)
	}
	read, err := loadQuota(path)
	if err != nil || len(read.Data) != 1 || !read.Data[0].ReadAt.Equal(when) {
		t.Fatal("cache changed source time")
	}
	info, _ := os.Stat(path)
	if info.Mode().Perm() != 0600 {
		t.Fatal("shared quota cache")
	}
	link := filepath.Join(filepath.Dir(path), "link")
	if err := os.Symlink(path, link); err != nil {
		t.Fatal(err)
	}
	if _, err := loadQuota(link); err == nil {
		t.Fatal("followed cache symlink")
	}
	if err := os.Chmod(path, 0644); err != nil {
		t.Fatal(err)
	}
	if _, err := loadQuota(path); err == nil {
		t.Fatal("accepted shared cache")
	}
}
