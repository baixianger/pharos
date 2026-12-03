class Pharos < Formula
  desc "Personal coding-agent Node with a persistent Server connection"
  homepage "https://github.com/baixianger/pharos"
  url "https://github.com/baixianger/pharos/releases/download/v2.0.0/pharos-darwin-arm64.tar.gz"
  version "2.0.0"
  sha256 "e88d66d6f54e68765b9dcf4011d077aff3467afb998d09da7843f065959dd2c9"
  license "MIT"

  depends_on arch: :arm64
  depends_on macos: :ventura
  depends_on "node"

  def install
    libexec.install Dir["*"]
    bin.install_symlink libexec/"bin/pharos"
    (bin/"pharos-node").write_env_script libexec/"bin/pharos-node",
      PHAROS_SERVICE_MANAGER: "homebrew",
      PHAROS_BINARY: opt_libexec/"bin/pharos"
  end

  def caveats
    "Run pharos-node setup to sign in, enroll this Mac and start the background service."
  end

  service do
    run [opt_bin/"pharos-node", "run"]
    keep_alive true
    environment_variables PATH: "#{Dir.home}/.local/bin:#{Dir.home}/.cargo/bin:#{std_service_path_env}"
    log_path "#{Dir.home}/Library/Application Support/Pharos/node-service/node.log"
    error_log_path "#{Dir.home}/Library/Application Support/Pharos/node-service/node.log"
  end

  test do
    assert_match "pharos", shell_output("#{bin}/pharos --version")
    assert_match "pharos-magpie-reader", shell_output("#{libexec}/bin/pharos-magpie-reader --version")
  end
end
