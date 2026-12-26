class Brewcat < Formula
  desc "Visual catalog of Homebrew packages, skills and MCP servers for devs and gamers"
  homepage "https://github.com/1985epma/homebrew-brewcat"
  url "https://github.com/1985epma/homebrew-brewcat/archive/refs/tags/v0.2.2.tar.gz"
  sha256 "e1a21e5ae0820affc0cf92d23bc066ad8f6222ab3e7b7b6c80fe8a943bd076ec"
  license "MIT"

  depends_on "rust" => :build

  def install
    system "cargo", "install", *std_cargo_args
  end

  def caveats
    <<~EOS
      Run the app with:
        brewcat

      On Linux the window needs a graphical session and OpenGL/EGL or Vulkan drivers.
      The command line (brewcat --help) works without them.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/brewcat --version")
    # These read the built-in catalog only; none of them runs brew.
    assert_match "Git Pro", shell_output("#{bin}/brewcat kits --json")
    assert_match "117-labs", shell_output("#{bin}/brewcat profiles")
  end
end
