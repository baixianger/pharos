//go:build darwin || linux

package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"sync"
	"syscall"
	"time"

	"github.com/yetone/magpie/internal/appdir"
	_ "github.com/yetone/magpie/internal/gateway" // registers the no-model Claude /usage reader; starts no server
	"github.com/yetone/magpie/internal/provider"
	"github.com/yetone/magpie/internal/settings"
)

type quotaRequest struct {
	PayloadVersion int  `json:"payloadVersion"`
	Refresh        bool `json:"refresh"`
}

type quotaReport struct {
	PayloadVersion   int               `json:"payloadVersion"`
	UpstreamRevision string            `json:"upstreamRevision"`
	Object           string            `json:"object"`
	Data             []provider.Quota  `json:"data"`
	Failures         map[string]string `json:"failures"`
}

func quotaPolicy() []byte {
	data, err := json.Marshal(settings.Settings{NoStats: true, QuotaReads: "asked"})
	if err != nil {
		panic("fixed quota policy cannot be encoded")
	}
	return data
}

func quotaBootstrap(profile string) error {
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	worker, err := prepareWithPolicy(profile, exe, quotaPolicy())
	if err != nil {
		return err
	}
	return syscall.Exec(worker, []string{worker, "--quota-worker"}, os.Environ())
}

func decodeQuota(reader io.Reader) (quotaRequest, error) {
	var request quotaRequest
	data, err := io.ReadAll(io.LimitReader(reader, 8193))
	if err != nil || len(data) > 8192 {
		return request, errors.New("invalid quota request")
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if decoder.Decode(&request) != nil || decoder.Decode(new(any)) != io.EOF || request.PayloadVersion != 1 {
		return request, errors.New("invalid quota request")
	}
	return request, nil
}

func quotaWorker() error {
	request, err := decodeQuota(os.Stdin)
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
	dataDir := filepath.Join(filepath.Dir(exe), "data")
	if appdir.Config() != dataDir || settings.AccountDiscoveryOff() {
		return errors.New("quota profile isolation failed")
	}
	policy, err := os.ReadFile(filepath.Join(dataDir, "settings.json"))
	if err != nil || !bytes.Equal(policy, quotaPolicy()) {
		return errors.New("quota policy changed")
	}
	tmp := filepath.Join(dataDir, "tmp")
	if err := privateDir(tmp); err != nil {
		return err
	}
	if err := os.Setenv("TMPDIR", tmp); err != nil {
		return err
	}
	// The durable, Pharos-owned cache survives helper binary upgrades. It
	// contains projected observations only, never credentials or raw replies.
	path := filepath.Join(filepath.Dir(filepath.Dir(exe)), "quota-cache.json")
	report, err := loadQuota(path)
	if err != nil {
		return err
	}
	if request.Refresh {
		ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
		defer cancel()
		report = collectQuota(ctx, report, provider.PharosNativeQuota)
		if err := saveQuota(path, report); err != nil {
			return err
		}
	} else {
		// Cached reads ask no CLI, Keychain, credential file or vendor.
		for i := range report.Data {
			if report.Data[i].ReadAt != nil {
				report.Data[i].AsOf = report.Data[i].ReadAt
			}
		}
	}
	return json.NewEncoder(os.Stdout).Encode(report)
}

func emptyQuota() quotaReport {
	return quotaReport{PayloadVersion: 1, UpstreamRevision: revision, Object: "list", Data: []provider.Quota{}, Failures: map[string]string{}}
}

func loadQuota(path string) (quotaReport, error) {
	report := emptyQuota()
	info, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		return report, nil
	}
	if err != nil || !info.Mode().IsRegular() || info.Mode().Perm()&0077 != 0 || info.Size() > 512*1024 {
		return report, errors.New("invalid quota cache")
	}
	data, err := os.ReadFile(path)
	if err != nil || json.Unmarshal(data, &report) != nil || report.PayloadVersion != 1 || report.Object != "list" || report.UpstreamRevision != revision {
		return emptyQuota(), errors.New("invalid quota cache")
	}
	for _, card := range report.Data {
		if card.Provider != "codex" && card.Provider != "claude" {
			return emptyQuota(), errors.New("invalid cached provider")
		}
	}
	return report, nil
}

func saveQuota(path string, report quotaReport) error {
	data, err := json.Marshal(report)
	if err != nil || len(data) > 512*1024 {
		return errors.New("quota cache too large")
	}
	file, err := os.CreateTemp(filepath.Dir(path), ".quota-")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	if _, err := file.Write(data); err != nil {
		file.Close()
		return err
	}
	if err := file.Close(); err != nil {
		return err
	}
	return os.Rename(file.Name(), path)
}

type quotaFetch func(context.Context, string) ([]provider.Quota, error)

func collectQuota(ctx context.Context, old quotaReport, fetch quotaFetch) quotaReport {
	out := emptyQuota()
	type answer struct {
		cards []provider.Quota
		err   error
	}
	answers := make([]answer, 2)
	ids := []string{"claude", "codex"}
	var done sync.WaitGroup
	for i, id := range ids {
		done.Add(1)
		go func() { defer done.Done(); answers[i].cards, answers[i].err = fetch(ctx, id) }()
	}
	done.Wait()
	for i, id := range ids {
		if answers[i].err == nil {
			out.Data = append(out.Data, answers[i].cards...)
			continue
		}
		reason := answers[i].err.Error()
		// Only these fixed categories cross IPC; never a native error string.
		switch reason {
		case "native_sign_in_unavailable", "native_sign_in_changed", "native_quota_provider_unsupported", "native_access_refused":
			out.Failures[id] = reason
		default:
			out.Failures[id] = "native_quota_read_failed"
			for _, card := range old.Data {
				if card.Provider == id {
					if card.ReadAt != nil {
						card.AsOf = card.ReadAt
					}
					out.Data = append(out.Data, card)
				}
			}
		}
	}
	return out
}
