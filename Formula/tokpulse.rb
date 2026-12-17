class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.0"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.0/tokpulse-v0.1.0-aarch64-apple-darwin.tar.gz"
      sha256 "d7aa48a559ee297c5e1907dd34f9eb8b460ca9b8db37559a8975cdc24d81c524"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.0/tokpulse-v0.1.0-x86_64-apple-darwin.tar.gz"
      sha256 "3d05f14ad6e3095497f035b44e782c84ee79fd84d326c87d90e72bfddbad8973"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.0/tokpulse-v0.1.0-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "4f935478469c0d29d69a25f1dc1b730fe0eaa91aff6be6b7ba40febe68795418"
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
