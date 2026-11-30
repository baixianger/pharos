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

func TestPharosCodexAppServerQuotaProjectsOnlyReportedWindows(t *testing.T) {
	var sent strings.Builder
	q, err := pharosReadCodexQuota(&sent, strings.NewReader(`{"id":1,"result":{}}
{"method":"account/updated","params":{}}
{"id":2,"result":{"account":{"type":"chatgpt","email":"unused@example.invalid"}}}
{"id":3,"result":{"rateLimits":{"primary":{"usedPercent":0,"windowDurationMins":300,"resetsAt":1764547200},"secondary":null,"planType":"pro"}}}
{"id":4,"result":{"account":{"type":"chatgpt","email":"unused@example.invalid"}}}
`))
	if err != nil || q.Plan != "pro" || len(q.Windows) != 1 || q.Windows[0].Name != "5 hours" ||
		q.Windows[0].Used != 0 || q.Windows[0].ResetsAt.Unix() != 1764547200 || q.User != "" {
		t.Fatalf("unexpected projected quota: %+v, %v", q, err)
	}
	if !strings.Contains(sent.String(), `"refreshToken":false`) || !strings.Contains(sent.String(), "account/rateLimits/read") {
		t.Fatal("expected read-only account RPCs")
	}
}

func TestPharosCodexAppServerQuotaDoesNotAskForAPICredentials(t *testing.T) {
	var sent strings.Builder
	_, err := pharosReadCodexQuota(&sent, strings.NewReader(`{"id":1,"result":{}}
{"id":2,"result":{"account":{"type":"apiKey"}}}
`))
	if err == nil || err.Error() != "native_sign_in_unavailable" || strings.Contains(sent.String(), "account/rateLimits/read") {
		t.Fatal("quota must be scoped to signed-in ChatGPT accounts")
	}
}

func TestPharosCodexRejectsAccountSwitchDuringQuotaRead(t *testing.T) {
	var sent strings.Builder
	_, err := pharosReadCodexQuota(&sent, strings.NewReader(`{"id":1,"result":{}}
{"id":2,"result":{"account":{"type":"chatgpt","email":"first@example.invalid"}}}
{"id":3,"result":{"rateLimits":{"primary":{"usedPercent":50}}}}
{"id":4,"result":{"account":{"type":"chatgpt","email":"second@example.invalid"}}}
`))
	if err == nil || err.Error() != "native_sign_in_changed" {
		t.Fatalf("expected changed account, got %v", err)
	}
}

func TestPharosCodexProjectsQuotaBucketsOnce(t *testing.T) {
	var sent strings.Builder
	q, err := pharosReadCodexQuota(&sent, strings.NewReader(`{"id":1,"result":{}}
{"id":2,"result":{"account":{"type":"chatgpt","email":"unused@example.invalid"}}}
{"id":3,"result":{"rateLimits":{"primary":{"usedPercent":10,"windowDurationMins":300}},"rateLimitsByLimitId":{"codex":{"primary":{"usedPercent":10,"windowDurationMins":300}},"codex_other":{"limitName":"Other","secondary":{"usedPercent":20,"windowDurationMins":10080}}}}}
{"id":4,"result":{"account":{"type":"chatgpt","email":"unused@example.invalid"}}}
`))
	if err != nil || len(q.Windows) != 2 || q.Windows[0].Name != "5 hours" || q.Windows[1].Name != "Other · 7 days" {
		t.Fatalf("unexpected projected windows: %+v, %v", q.Windows, err)
	}
}

func TestPharosCodexRejectsAccountEventDuringQuotaRead(t *testing.T) {
	var sent strings.Builder
	_, err := pharosReadCodexQuota(&sent, strings.NewReader(`{"id":1,"result":{}}
{"id":2,"result":{"account":{"type":"chatgpt","email":"unused@example.invalid"}}}
{"method":"account/updated","params":{"authMode":null}}
{"id":3,"result":{"rateLimits":{"primary":{"usedPercent":10}}}}
{"id":4,"result":{"account":{"type":"chatgpt","email":"unused@example.invalid"}}}
`))
	if err == nil || err.Error() != "native_sign_in_changed" {
		t.Fatalf("expected changed account, got %v", err)
	}
}
