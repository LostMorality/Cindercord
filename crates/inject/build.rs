#[path = "../loader/winres.rs"] mod winres;

/// The only manifest in Cindercord.exe (winres keeps MinGW's default one
/// out): runs without elevation, tells Windows it knows Windows 10 and 11 so
/// no compatibility shims apply, draws its message boxes sharp at any display
/// scale, and accepts paths past `MAX_PATH`. Common Controls 6 has the task
/// dialog that asks which of several Discord installs to start. Every Win32
/// call it makes is a `W` one, so it needs no UTF-8 code page.
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;

fn main() {
   winres::embed_with_icon(
      winres::Kind::App,
      "Cindercord.exe",
      "Cindercord",
      Some(MANIFEST),
      Some(std::path::Path::new("cindercord.ico")),
   );
}
