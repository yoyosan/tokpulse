class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.4"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.4/tokpulse-v0.1.4-aarch64-apple-darwin.tar.gz"
      sha256 "7b4077b5fdee2f42640994fe8551479e076fd70f8352576662ea2192125edfb0"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.4/tokpulse-v0.1.4-x86_64-apple-darwin.tar.gz"
      sha256 "9c30d46f3c1ffc46f8b9928073c291197db6aefc03957bacb81beee6356472d8"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.4/tokpulse-v0.1.4-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "3021a0d52454d939f00decfa21e7d5a32cf68cfc772ec7fe008be7defdbb1286"
    end
  end

  def install
    bin.install "tokpulse"
  end

  def caveats
    <<~EOS
      Start the menu bar / tray daemon:
        tokpulse tray

      Or install login autostart:
        tokpulse autostart install
    EOS
  end

  test do
    assert_match "tokpulse", shell_output("#{bin}/tokpulse --version")
  end
end
