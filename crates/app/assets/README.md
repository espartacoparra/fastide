# Bundled assets

`codicon.ttf` is the official Visual Studio Code Codicon icon font.

- Source: https://github.com/microsoft/vscode-codicons
- License: MIT (Copyright Microsoft Corporation)

It is embedded into the `app` binary via `include_bytes!` and registered with the
GPUI text system at startup, so all icon glyphs render with the same shapes VS
Code uses.
