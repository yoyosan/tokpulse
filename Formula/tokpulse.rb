class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.6"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.6/tokpulse-v0.1.6-aarch64-apple-darwin.tar.gz"
      sha256 "4aae9243c1cfd9e67741426c683bca794241c61f585d27b3a2f4ae906b6aae8c"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.6/tokpulse-v0.1.6-x86_64-apple-darwin.tar.gz"
      sha256 "1175a0c3a0ab16aef927148570d8cdc61b893fa15f0875c6b2cfdc690ee41b46"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.6/tokpulse-v0.1.6-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "c565beb07d26b8a8a18f2fc55e88800d853d487b8ec31058b2deafd299cfe1f0"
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
