class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.1"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.1/tokpulse-v0.1.1-aarch64-apple-darwin.tar.gz"
      sha256 "afebbc63252da6b7cd1ebd0c6789b204fa835db9128259cd53ff0b2c1c5df506"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.1/tokpulse-v0.1.1-x86_64-apple-darwin.tar.gz"
      sha256 "bf3e4e005c25a6454246e1be4ba42e25ee11340052a8190252f779f4a0c5c8a3"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.1/tokpulse-v0.1.1-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "20c27c82f177eb5db088951c962d391fd641d777ee34f0655845e2c1c842ac46"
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
