---
summary: 在 macOS 上跑 pharos-server 的 identity 相关 Rust 测试，需设置 ICU 环境变量，迁移测试还需 PHAROS_TEST_MIGRATION_EVIDENCE_PARENT 指向无符号链接的私有目录；否则会编译失败或出现看似逻辑错误的 Refused。
---

# macOS 上运行 pharos-server 的 Rust 测试

## 环境

rustc 1.99.0、cargo 1.99.0、Homebrew `icu4c@79`，macOS（Darwin）。ICU 版本以本机实际安装的为准，下面的 `79` 须与之一致。

## 现象一：编译或链接失败

- 编译阶段：`environment variable RUST_ICU_MAJOR_VERSION_NUMBER not defined at compile time`，随后一串 `cannot find type UErrorCode`。
- 补上版本号后，链接阶段：`linking with cc failed`。
- 触发条件：打开 `identity` 或 `local-invitation-test` feature。Cargo.lock 中有 `rust_icu_*`，具体由哪个依赖引入这里没有追查。

处理：

```bash
export PATH=/opt/homebrew/opt/icu4c@79/bin:$PATH
export RUST_ICU_MAJOR_VERSION_NUMBER=79
export LIBRARY_PATH=/opt/homebrew/opt/icu4c@79/lib
export DYLD_FALLBACK_LIBRARY_PATH=/opt/homebrew/opt/icu4c@79/lib
cd rust && cargo test -p pharos-server --features local-invitation-test --lib
```

没有 `pkg-config` 也能编译通过。不带 feature 时过滤到 0 个测试，不是通过。

## 现象二：迁移测试返回 `Refused`

- 测试：`local_invite_migration::tests` 下的两个迁移测试。
- 症状：`called Result::unwrap() on an Err value: Refused`。
- 根因：迁移代码以不跟随符号链接的方式打开数据库，`SQLITE_CANTOPEN_SYMLINK`（扩展码 1550）。默认临时目录 `/var/folders/...` 中的 `/var` 在 macOS 上是指向 `/private/var` 的符号链接，所以被拒。错误被 `map_err(|_| Refused)` 吞掉，看不出原因。
- 处理：把 `PHAROS_TEST_MIGRATION_EVIDENCE_PARENT` 设为一个无符号链接、权限 0700 的绝对路径目录。该目录下生成的夹具会被保留，需自行清理。

```bash
mkdir -p /private/tmp/pharos-migration-evidence && chmod 700 /private/tmp/pharos-migration-evidence
PHAROS_TEST_MIGRATION_EVIDENCE_PARENT=/private/tmp/pharos-migration-evidence \
  cargo test -p pharos-server --features local-invitation-test --lib local_invite_migration
```

## 证据

改动前后各跑一次：未设该变量时 2 个迁移测试失败，设置后 4 个测试全部通过。

## 边界

只在 macOS、上述工具链版本下验证。Linux 的临时目录通常不含符号链接，未验证是否需要设置第二个变量。ICU 的版本对应关系仅在 `icu4c@79` 上验证。
