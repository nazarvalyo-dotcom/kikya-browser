# Build order matters: the installer stub embeds the browser exe
# (include_bytes!), so the browser must be built first.
cargo build --release --locked
if ($LASTEXITCODE -ne 0) { exit 1 }
cargo build --release --locked --manifest-path installer/Cargo.toml
if ($LASTEXITCODE -ne 0) { exit 1 }
Copy-Item -Force installer/target/release/kikya-installer.exe KikyaBrowser-Setup.exe
Copy-Item -Force target/release/chromium-rust.exe kikya-browser.exe
Write-Host "Built KikyaBrowser-Setup.exe (installer) and kikya-browser.exe (portable)"
