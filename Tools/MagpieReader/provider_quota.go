// Pharos-owned provider seam. All native parsing, usage requests and quota
// projection are the pinned Magpie implementation. No CLI startup, provider
// catalogue, account remembering, token renewal or migration is invoked.
package provider

import (
	"context"
	"errors"
	"os"
	"time"

	"github.com/yetone/magpie/internal/settings"
)

// PharosNativeQuota reads only the named native source. In particular, do not
// call Accounts/All/QuotaReport and filter afterwards: those discover unrelated
// credentials and may remember sign-ins. Passive reads are handled outside this
// package and never enter any native source.
func PharosNativeQuota(ctx context.Context, agent string) ([]Quota, error) {
	if settings.AccountDiscoveryOff() {
		return nil, errAccountDiscoveryOff
	}
	ctx = Asked(ctx)
	q := SubscriptionQuota{Provider: agent, Windows: []QuotaWindow{}}
	switch agent {
	case "codex":
		q.Name = "Codex"
		// This upstream accessor deliberately leaves expired credentials for
		// Codex itself to renew. A quota read never rotates or writes auth.
		token, account, err := CodexSignInAsKept()
		if err != nil {
			return nil, errors.New("native_sign_in_unavailable")
		}
		home, err := os.UserHomeDir()
		if err != nil {
			return nil, errors.New("native_sign_in_unavailable")
		}
		p, ok := codexAccount(home)
		if !ok {
			return nil, errors.New("native_sign_in_unavailable")
		}
		q.User = p.Account.User
		q.Plan, q.Windows, q.Resets, q.Balance, q.Held, err = codexWindows(ctx, token, account)
		// Attribute no reading to an account switched while it was in flight.
		after, afterAccount, afterErr := CodexSignInAsKept()
		if afterErr != nil || after != token || afterAccount != account {
			return nil, errors.New("native_sign_in_changed")
		}
		if err != nil {
			var status *accountStatusError
			if errors.As(err, &status) && (status.status == 401 || status.status == 403) {
				return nil, errors.New("native_access_refused")
			}
			return nil, errors.New("native_quota_read_failed")
		}
	case "claude":
		q.Name = "Claude Code"
		// Ask the CLI who is signed in; do not enter claudeCredential(), whose
		// fallback path can repair a native Keychain item. /usage is the
		// noninteractive, no-model upstream reader installed by gateway init.
		user, plan, out, ok := askClaudeStatus()
		if ok && !out {
			user, _ = claudeSignedInUser("", plan, user)
		}
		if !ok || out || user == "" {
			return nil, errors.New("native_sign_in_unavailable")
		}
		q.User, q.Plan = user, plan
		var err error
		q.Windows, err = readClaudeUsage(ctx, "")
		if err != nil {
			if claudeDenied(err.Error()) {
				return nil, errors.New("native_access_refused")
			}
			return nil, errors.New("native_quota_read_failed")
		}
		after, afterPlan, out, ok := askClaudeStatus()
		if ok && !out {
			after, _ = claudeSignedInUser("", afterPlan, after)
		}
		if !ok || out || after != user {
			return nil, errors.New("native_sign_in_changed")
		}
	default:
		return nil, errors.New("native_quota_provider_unsupported")
	}
	q = readNow(q)
	return quotaReport([]SubscriptionQuota{q}, nil, nil, time.Now()), nil
}
