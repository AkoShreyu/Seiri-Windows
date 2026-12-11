using Seiri.Core;

namespace Seiri.Tests;

public class AppVersionTests
{
    [Fact]
    public void Assembly_and_display_version_match_0_6_0()
    {
        var asm = typeof(AppVersion).Assembly;
        Assert.Equal(new Version(0, 6, 0, 0), asm.GetName().Version);
        Assert.Equal("0.6.0", AppVersion.FromAssembly(asm));
    }
}
