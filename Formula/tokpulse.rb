class Tokpulse < Formula
  desc "100% local, zero-telemetry AI coding agent throughput & bottleneck monitor"
  homepage "https://github.com/yoyosan/tokpulse"
  version "0.1.7"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.7/tokpulse-v0.1.7-aarch64-apple-darwin.tar.gz"
      sha256 "0753e0d00881e8257f6826277a3fe64933d989d8d72f19d414c6df60bb05cfc5"
    else
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.7/tokpulse-v0.1.7-x86_64-apple-darwin.tar.gz"
      sha256 "7983100deb1aa2b7093c0859c3880c2dbcb40b6fbf589191da6f7e9abb7d2b59"
    end
  end

  on_linux do
    if Hardware::CPU.intel?
      url "https://github.com/yoyosan/tokpulse/releases/download/v0.1.7/tokpulse-v0.1.7-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "bd6fce5e829a4133768c4c2c7e8308f3aa0383acfeb80b4f870fdb9daa313b59"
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
