class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.5"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.5/tokpulse-v0.1.5-aarch64-apple-darwin.tar.gz"
      sha256 "71a0c3c1bc60e885deb824456ef1bd24acdf1be4e587f703d3743bacc9c0eb5f"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.5/tokpulse-v0.1.5-x86_64-apple-darwin.tar.gz"
      sha256 "9d536031dbc5a990aee55cc08a21bfaf40dd3e3ad1f0b3169bb6e43390148b94"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.5/tokpulse-v0.1.5-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "22d0a497cfad786dc56a0df6d84b73fa63996bacd8e3e712510d178891da6350"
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
