// Pharos-owned provider seam. All native parsing, usage requests and quota
// projection are the pinned Magpie implementation. No CLI startup, provider
// catalogue, account remembering, token renewal or migration is invoked.
package provider

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"sort"
	"strings"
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
			return pharosCodexAppServerQuota(ctx)
		}
		home, err := os.UserHomeDir()
		if err != nil {
			return nil, errors.New("native_sign_in_unavailable")
		}
		p, ok := codexAccount(home)
		if !ok {
			return pharosCodexAppServerQuota(ctx)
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

// Let Codex resolve its native credentials when the pinned store reader cannot.
// Only account metadata and usage are requested, via the local stdio transport.
func pharosCodexAppServerQuota(ctx context.Context) ([]Quota, error) {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	cmd := exec.CommandContext(ctx, "codex", "app-server", "--listen", "stdio://")
	input, err := cmd.StdinPipe()
	if err != nil {
		return nil, errors.New("native_quota_read_failed")
	}
	defer input.Close()
	output, err := cmd.StdoutPipe()
	if err != nil || cmd.Start() != nil {
		return nil, errors.New("native_quota_read_failed")
	}
	defer func() {
		cancel()
		_ = cmd.Wait()
	}()
	q, err := pharosReadCodexQuota(input, output)
	if err != nil {
		return nil, err
	}
	q = readNow(q)
	return quotaReport([]SubscriptionQuota{q}, nil, nil, time.Now()), nil
}

func pharosReadCodexQuota(input io.Writer, output io.Reader) (SubscriptionQuota, error) {
	q := SubscriptionQuota{Provider: "codex", Name: "Codex", Windows: []QuotaWindow{}}
	readFailed := errors.New("native_quota_read_failed")
	accountChanged := errors.New("native_sign_in_changed")
	readingQuota := false
	request := json.NewEncoder(input)
	lines := bufio.NewScanner(io.LimitReader(output, 512*1024))
	lines.Buffer(make([]byte, 4096), 256*1024)
	rpc := func(id int, method string, params any, result any) error {
		msg := map[string]any{"id": id, "method": method}
		if params != nil {
			msg["params"] = params
		}
		if request.Encode(msg) != nil {
			return readFailed
		}
		for lines.Scan() {
			var reply struct {
				ID     int    `json:"id"`
				Method string `json:"method"`
				Params struct {
					Reason string `json:"reason"`
				} `json:"params"`
				Result json.RawMessage `json:"result"`
			}
			if json.Unmarshal(lines.Bytes(), &reply) != nil {
				continue
			}
			if readingQuota && reply.Method == "account/updated" && reply.Params.Reason != "workspaceRoutingReady" {
				return accountChanged
			}
			if reply.ID != id {
				continue
			}
			if json.Unmarshal(reply.Result, result) != nil {
				return readFailed
			}
			return nil
		}
		return readFailed
	}
	client := map[string]any{"clientInfo": map[string]string{"name": "pharos", "version": "1"}}
	if err := rpc(1, "initialize", client, new(json.RawMessage)); err != nil {
		return q, err
	}
	if request.Encode(map[string]string{"method": "initialized"}) != nil {
		return q, readFailed
	}
	type accountInfo struct {
		Account struct {
			Type  string `json:"type"`
			Email string `json:"email"`
			Plan  string `json:"planType"`
		} `json:"account"`
		Workspace struct {
			AccountID string `json:"chatgptAccountId"`
		} `json:"workspaceRouting"`
	}
	var identity accountInfo
	accountParams := map[string]bool{"refreshToken": false}
	if err := rpc(2, "account/read", accountParams, &identity); err != nil {
		return q, err
	}
	if (identity.Account.Type != "chatgpt" && identity.Account.Type != "personalAccessToken") || identity.Account.Email == "" {
		return q, errors.New("native_sign_in_unavailable")
	}
	type window struct {
		Used     *float64 `json:"usedPercent"`
		Minutes  int64    `json:"windowDurationMins"`
		ResetsAt int64    `json:"resetsAt"`
	}
	type bucket struct {
		Name      string  `json:"limitName"`
		Primary   *window `json:"primary"`
		Secondary *window `json:"secondary"`
		Plan      string  `json:"planType"`
	}
	var usage struct {
		RateLimits bucket            `json:"rateLimits"`
		Buckets    map[string]bucket `json:"rateLimitsByLimitId"`
		AccountID  string            `json:"accountId"`
	}
	readingQuota = true
	if err := rpc(3, "account/rateLimits/read", nil, &usage); err != nil {
		return q, err
	}
	var after accountInfo
	if err := rpc(4, "account/read", accountParams, &after); err != nil {
		return q, err
	}
	if identity != after || (after.Workspace.AccountID != "" && usage.AccountID != "" && after.Workspace.AccountID != usage.AccountID) {
		return q, accountChanged
	}
	q.Plan = usage.RateLimits.Plan
	if q.Plan == "" {
		q.Plan = identity.Account.Plan
	}
	appendWindows := func(name string, limit bucket) {
		for i, w := range []*window{limit.Primary, limit.Secondary} {
			if w == nil || w.Used == nil {
				continue
			}
			label := []string{"Primary", "Secondary"}[i]
			switch {
			case w.Minutes > 0 && w.Minutes%1440 == 0:
				label = fmt.Sprintf("%d days", w.Minutes/1440)
			case w.Minutes > 0 && w.Minutes%60 == 0:
				label = fmt.Sprintf("%d hours", w.Minutes/60)
			case w.Minutes > 0:
				label = fmt.Sprintf("%d min", w.Minutes)
			}
			if name != "" {
				label = name + " · " + label
			}
			quotaWindow := QuotaWindow{Name: label, Used: *w.Used}
			if w.ResetsAt > 0 {
				reset := time.Unix(w.ResetsAt, 0).UTC()
				quotaWindow.ResetsAt = &reset
			}
			q.Windows = append(q.Windows, quotaWindow)
		}
	}
	if len(usage.Buckets) == 0 {
		appendWindows("", usage.RateLimits)
	} else {
		ids := make([]string, 0, len(usage.Buckets))
		for id := range usage.Buckets {
			ids = append(ids, id)
		}
		sort.Strings(ids)
		for _, id := range ids {
			limit := usage.Buckets[id]
			label := strings.TrimSpace(limit.Name)
			if label == "" && id != "codex" {
				label = id
			}
			appendWindows(label, limit)
		}
	}
	if len(q.Windows) == 0 {
		return q, readFailed
	}
	return q, nil
}
