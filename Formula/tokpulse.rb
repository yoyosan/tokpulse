class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.9"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.9/tokpulse-v0.1.9-aarch64-apple-darwin.tar.gz"
      sha256 "162ef2e87508ce11a7b5610b2304749112be3d08f8b0eaf175f835bddd295898"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.9/tokpulse-v0.1.9-x86_64-apple-darwin.tar.gz"
      sha256 "bf70abef54551e33e9342b72ab197de5b7161fccee85fe851211256446754ed3"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.9/tokpulse-v0.1.9-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "cbe9318fcf9c768d5c2fa6edc8bd891ed5ac66c8b92ff13521706a41b2ea3e3d"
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
