class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.11"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.11/tokpulse-v0.1.11-aarch64-apple-darwin.tar.gz"
      sha256 "bd8ee851dc77dd2355cccb8f5a5a9f19a2ec2f1f5575d6f14c97419b67dd4284"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.11/tokpulse-v0.1.11-x86_64-apple-darwin.tar.gz"
      sha256 "3946ed3f68af8b5a01a0a333f6013a1e13828fd8f92b27f10a7a4e05b08d4848"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.11/tokpulse-v0.1.11-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "6e43743f2c1c5e4845f76da24bb10202119178f9155354ddcce89dc976149cc9"
    end
  end

  def install
    bin.install "tokpulse"
  end

  def caveats
    <<~EOS
      Start the menu bar / tray app now & at login:
        tokpulse autostart install

      Or run it in the foreground:
        tokpulse tray
    EOS
  end

  test do
    assert_match "tokpulse", shell_output("#{bin}/tokpulse --version")
  end
end
