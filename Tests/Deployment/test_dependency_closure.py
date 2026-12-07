import unittest
from Scripts.check_dependency_closure import violations


class DependencyClosureTest(unittest.TestCase):
    def test_clean_tree(self):
        self.assertEqual([], violations("tenant", "pharos-server v0.1.0\nrusqlite v0.1.0\n"))

    def test_rig_and_provider_are_rejected(self):
        self.assertEqual(["pharos-codex-adapter", "rig-core"], violations(
            "tenant", "pharos-server v0.1.0\nrig-core v0.44.0\npharos-codex-adapter v0.1.0\n"))

    def test_existing_provider_adapters_are_rejected_in_both_profiles(self):
        providers = ["pharos-adapter-acp", "pharos-adapter-agy", "pharos-adapter-cursor", "pharos-adapter-dsh", "pharos-codex-adapter"]
        for profile, root in (("tenant", "pharos-server"), ("client", "pharos-cli")):
            tree = f"{root} v0.1.0\n" + "".join(f"{name} v0.1.0\n" for name in providers)
            with self.subTest(profile=profile):
                self.assertEqual(providers, violations(profile, tree))

    def test_client_backend_roots_are_rejected(self):
        backend = ["pharos-chat", "pharos-daemon", "pharos-http", "pharos-mesh", "pharos-server"]
        tree = "pharos-cli v0.1.0\n" + "".join(f"{name} v0.1.0\n" for name in backend)
        self.assertEqual(backend, violations("client", tree))

    def test_client_local_sqlite_is_allowed(self):
        sqlite = ["rusqlite", "libsqlite3-sys", "sqlite-wasm-rs", "sqlx-sqlite"]
        tree = "pharos-cli v0.1.0\n" + "".join(f"{name} v0.1.0\n" for name in sqlite)
        self.assertEqual([], violations("client", tree))

    def test_client_sqlite_does_not_allow_backend_or_provider_dependencies(self):
        tree = "pharos-cli v0.1.0\nrusqlite v0.1.0\npharos-server v0.1.0\nrig-core v0.44.0\n"
        self.assertEqual(["pharos-server", "rig-core"], violations("client", tree))

    def test_client_model_providers_are_rejected(self):
        forbidden = ["rig-core", "rig-http", "rig-reqwest", "rig-tungstenite",
                     "async-openai", "anthropic", "openai"]
        tree = "pharos-cli v0.1.0\n" + "".join(f"{name} v0.1.0\n" for name in forbidden)
        self.assertEqual(sorted(forbidden), violations("client", tree))

    def test_client_transport_and_non_sqlite_sqlx_names_remain_allowed(self):
        self.assertEqual([], violations("client", "pharos-cli v0.1.0\nreqwest v0.12.0\nsqlx-core v0.8.0\n"))

    def test_bad_or_empty_input_fails_closed(self):
        for tree in ("", "garbled output\n"):
            with self.subTest(tree=tree), self.assertRaises(ValueError):
                violations("client", tree)


if __name__ == "__main__":
    unittest.main()
