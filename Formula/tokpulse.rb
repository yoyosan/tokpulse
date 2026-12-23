class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.8"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.8/tokpulse-v0.1.8-aarch64-apple-darwin.tar.gz"
      sha256 "a65796d427a1f8967def0e6bd47355bfc2fcf81eecc175dc5626a78b12ab18c7"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.8/tokpulse-v0.1.8-x86_64-apple-darwin.tar.gz"
      sha256 "33052c57609ba0074da57e3bf77c771e2dfc88a703e3c113a0610dc9cb8f1417"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.8/tokpulse-v0.1.8-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "0b751e35771de4a55c8ed6327e3e5efdbe4ae34c35e22ec7d55a0aa3ef791950"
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
