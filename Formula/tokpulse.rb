class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.10"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.10/tokpulse-v0.1.10-aarch64-apple-darwin.tar.gz"
      sha256 "aeca779d4b89aa8a5c181eb48036e868228444b3d3c425da6e9274c3db79c9c1"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.10/tokpulse-v0.1.10-x86_64-apple-darwin.tar.gz"
      sha256 "6ea6a8974b472c5f9db09bbf076fc0f3c26062f572f72efc7450ec513fd0936b"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.10/tokpulse-v0.1.10-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "a03fad9e4702547bc594ea3ced4fbfe99e29f8e1469b6498a9dc916ac4c10a9b"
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
