# Codex Usage for OpenDeck

![5-hour key](io.github.mspiechowicz.codex.sdPlugin/icons/key-session.png)
![Weekly key](io.github.mspiechowicz.codex.sdPlugin/icons/key-weekly.png)

See your Codex **5-hour** and **weekly** limits and reset countdowns on Linux with OpenDeck 6 or later. Adapted from [opendeck-claude](https://github.com/MSpiechowicz/opendeck-claude).

## Install

1. Install the Codex CLI and run `codex login` with your ChatGPT account. OpenDeck needs to find `codex` on its PATH. You can also set `CODEX_BIN` to the absolute executable path in OpenDeck's environment.
2. With stable Rust and Python 3 installed, run `./build-zip.sh`. This builds for the current machine.
3. In OpenDeck, choose **Plugins → Install from file** and select `dist/CodexUsage.zip`. Drag either action from **Codex Usage** onto a key.

Choose white (default), blue, or a custom key color. The ring turns amber at 75% used and red at 90%. Choose **Used** or **Left** in the settings panel. **Use on all keys** copies the display mode and key color to the other visible Codex keys. Press a key to refresh both limits. Reads are spaced at least 20 seconds apart and run automatically every three minutes.

## Data and troubleshooting

The plugin starts `codex app-server` over standard input and output and requests `account/rateLimits/read`. The CLI handles sign-in and network access. The plugin never reads credential files. Only windows of 300 and 10,080 minutes are displayed. A missing window shows **No data**.

Run `target/release/codex-usage --usage` to check the response. **CLI missing** means the executable could not start. For **No login** or **Log in again**, run `codex login`. After a temporary failure the last reading remains visible and is marked offline after 15 minutes.

## Development

Run `cargo test --locked` for unit tests and a simulated OpenDeck session with a fake Codex CLI. Regenerate the icons with `tools/make-icons.sh` and librsvg's `rsvg-convert`. The manual Release workflow on main builds for Linux x86_64 and aarch64, updates the version and publishes a GitHub release.
