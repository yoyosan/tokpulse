class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.3"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.3/tokpulse-v0.1.3-aarch64-apple-darwin.tar.gz"
      sha256 "496477f1efb86b66e36a44d36e5d1d50ce0920a9cd0853b5dd25fae0dc685de9"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.3/tokpulse-v0.1.3-x86_64-apple-darwin.tar.gz"
      sha256 "2378c321b730e371735162c5c07a4feabc54d6c2945cfdda2f76a5905a89a51b"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.3/tokpulse-v0.1.3-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "8316c52463cbd59cefe8dc3532812acbfe8cf1a52c5af7238f9144c7f3174677"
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
