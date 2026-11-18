package provider

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/yetone/magpie/internal/testenv"
)

func TestPharosQuotaReadsNativeCodexWithoutRenewalOrAccountMigration(t *testing.T) {
	signIn(t)
	t.Setenv("MAGPIE_NO_ACCOUNTS", "")
	path := codexAuthPath()
	before, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	codexUsageServing(t, 200, realCodexUsage)
	cards, err := PharosNativeQuota(context.Background(), "codex")
	if err != nil || len(cards) != 1 || cards[0].ReadAt == nil || cards[0].Plan != "pro" || len(cards[0].Windows) != 1 {
		t.Fatalf("native quota failed: %v", err)
	}
	after, err := os.ReadFile(path)
	if err != nil || string(before) != string(after) {
		t.Fatal("quota read changed native sign-in")
	}
	if _, err := os.Stat(loginsPath()); !os.IsNotExist(err) {
		t.Fatal("quota read remembered native credentials")
	}
}

func TestPharosQuotaRefusalAndScope(t *testing.T) {
	signIn(t)
	t.Setenv("MAGPIE_NO_ACCOUNTS", "")
	codexUsageServing(t, 403, `{"detail":"private diagnostic"}`)
	if _, err := PharosNativeQuota(context.Background(), "codex"); err == nil || err.Error() != "native_access_refused" {
		t.Fatal("refusal was retained or leaked")
	}
	if _, err := PharosNativeQuota(context.Background(), "copilot"); err == nil || err.Error() != "native_quota_provider_unsupported" {
		t.Fatal("scope expanded")
	}
	t.Setenv("MAGPIE_NO_ACCOUNTS", "1")
	if _, err := PharosNativeQuota(context.Background(), "codex"); err != errAccountDiscoveryOff {
		t.Fatal("privacy gate ignored")
	}
}

func TestPharosClaudeQuotaUsesOnlyStatusAndUsageWithoutAccountRemembering(t *testing.T) {
	isolate(t)
	t.Setenv("MAGPIE_NO_ACCOUNTS", "")
	exe := filepath.Join(t.TempDir(), "claude")
	testenv.Program(t, exe, "#!/bin/sh\nif [ \"$1\" = auth ] && [ \"$2\" = status ]; then echo '{\"loggedIn\":true,\"email\":\"native-fixture@example.invalid\",\"subscriptionType\":\"max\"}'; else exit 17; fi\n")
	old := claudeExecutable
	claudeExecutable = func() string { return exe }
	t.Cleanup(func() { claudeExecutable = old })
	claudeCLIUsage.RLock()
	usage := claudeCLIUsage.f
	claudeCLIUsage.RUnlock()
	t.Cleanup(func() { UsageClaudeVia(usage) })
	runs := 0
	UsageClaudeVia(func(context.Context, string) (string, error) { runs++; return "Current session: 13% used\n", nil })
	cards, err := PharosNativeQuota(context.Background(), "claude")
	if err != nil || runs != 1 || len(cards) != 1 || len(cards[0].Windows) != 1 || cards[0].ReadAt == nil || !strings.Contains(cards[0].User, "native-fixture") {
		t.Fatalf("native Claude quota failed: %v", err)
	}
	if _, err := os.Stat(loginsPath()); !os.IsNotExist(err) {
		t.Fatal("remembered native account credentials")
	}
}
