---
summary: Original official shadcn block sources are preserved separately from the adapted Pharos interface.
---

The four directories contain `registry.txt` from `npx shadcn@latest view @shadcn/<name>` and the exact `content` fields extracted under `original/`; installed block-specific files sit beside them. The CLI used shadcn 4.23.0 with radix-nova, and install/dry-run logs and SHA-256 hashes are in `internal/evidence/2026-11-22-web-workspace/bootstrap/`. Shared components live in `src/components/ui/`; conflicts were declined, preserving the first installed version. These originals are reference material, not executable production pages.
