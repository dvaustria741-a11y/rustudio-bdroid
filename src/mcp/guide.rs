//! The Android connect guide shown in the MCP window: plain data built from
//! the live port and token, so the text can be checked without a device.

/// One numbered step: what to do, and optionally a command to copy.
pub struct Step {
    pub title: &'static str,
    pub body: &'static str,
    pub command: Option<String>,
}

/// The tunnel and proxy listen here; the proxy script's default.
pub const PROXY_PORT: u16 = 8789;

/// Problem and fix pairs for the bottom of the guide.
pub const FIXES: &[(&str, &str)] = &[
    (
        "Claude says it could not reach Rustudio, and the proxy shows ECONNREFUSED",
        "Android closed Rustudio in the background. Open it again, keep it on screen or in split screen, then reconnect in Claude.",
    ),
    (
        "The proxy window stays empty",
        "The tunnel is down or its address is old. Stop cloudflared with Ctrl+C, start it again, run the health check, and re-add the connector with the new address.",
    ),
    (
        "The proxy prints 401",
        "The token is wrong or was rotated. Copy it again from this window and restart the proxy.",
    ),
    (
        "cloudflared says 429",
        "Too many tunnels were made recently. Wait about 10 minutes or switch between Wi-Fi and mobile data.",
    ),
    (
        "command not found when starting the proxy",
        "A stray character was typed before LOCAL_TOKEN. Paste the command with the Copy button instead of typing it.",
    ),
    (
        "The Claude connector asks for a sign-in",
        "Choose the API key option and paste the token. If Claude offers no such option, add a header named x-api-key with the token as the value.",
    ),
];

/// Where the token goes in a command: the real one, or a marker when this
/// window runs without token auth.
fn token_word(token: Option<&str>) -> &str {
    token.filter(|t| !t.is_empty()).unwrap_or("YOUR_TOKEN")
}

pub fn steps(port: u16, token: Option<&str>) -> Vec<Step> {
    let tok = token_word(token);
    vec![
        Step {
            title: "Install Termux",
            body: "Install Termux from F-Droid or from its GitHub releases page. The Google Play version is outdated and will not work. Open Termux once it is installed.",
            command: None,
        },
        Step {
            title: "Install the tools (once)",
            body: "Paste this in Termux and press Enter. It installs Node.js, git and cloudflared.",
            command: Some("pkg update -y && pkg install -y nodejs git cloudflared".to_string()),
        },
        Step {
            title: "Get the proxy script (once)",
            body: "This downloads the Rustudio repo. To update it later, run: cd ~/rustudio-bdroid && git pull",
            command: Some("cd ~ && git clone -b android-support https://github.com/dvaustria741-a11y/rustudio-bdroid".to_string()),
        },
        Step {
            title: "Keep Rustudio alive",
            body: "Android closes background apps. Open phone Settings, Apps, Rustudio, Battery, and choose Unrestricted. In the Recents screen, lock Rustudio. While you use Claude, keep Rustudio on screen or in split screen with your browser.",
            command: None,
        },
        Step {
            title: "Check that Rustudio answers",
            body: "Open Termux and paste this. You must see serverInfo with the name rustudio. If you see nothing or Connection refused, Rustudio is closed: open it again.",
            command: Some(format!(
                "curl -s -m 10 -X POST http://127.0.0.1:{port}/mcp -H \"Authorization: Bearer {tok}\" -H \"Content-Type: application/json\" -H \"Accept: application/json, text/event-stream\" -d '{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"t\",\"version\":\"1\"}}}}}}'"
            )),
        },
        Step {
            title: "Start the proxy in Termux tab 1",
            body: "Leave it running. Wait for the line that says rustudio direct proxy on 0.0.0.0. Do not type anything in front of LOCAL_TOKEN.",
            command: Some(format!(
                "cd ~/rustudio-bdroid && LOCAL_TOKEN={tok} LOCAL_PORT={port} PORT={PROXY_PORT} node scripts/mcp-direct-proxy.mjs"
            )),
        },
        Step {
            title: "Start the tunnel in Termux tab 2",
            body: "Open a new tab with the swipe from the left edge of Termux, then New session. Paste this and leave it running. It prints an address that ends in trycloudflare.com. The address is new every time.",
            command: Some(format!("termux-wake-lock && cloudflared tunnel --url http://localhost:{PROXY_PORT} --protocol http2")),
        },
        Step {
            title: "Check the tunnel in Termux tab 3",
            body: "Replace NEW_ADDRESS with the address from tab 2. It must print: rustudio direct proxy ok",
            command: Some("curl -s NEW_ADDRESS/healthz".to_string()),
        },
        Step {
            title: "Add the connector in Claude",
            body: "In claude.ai open Settings, Connectors, Add custom connector. Server URL: NEW_ADDRESS/mcp (it must end in /mcp). Sign-in: API key, paste the token below, keep Send as Authorization Bearer. Tap Add, then enable the connector from the plus menu in a chat. Delete any older Rustudio connector first.",
            command: Some(tok.to_string()),
        },
        Step {
            title: "Confirm it works",
            body: "Termux tab 1 should print lines like POST /mcp initialize -> 200 and POST /mcp tools/list -> 200. Then ask Claude to read your Rustudio session.",
            command: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_carry_the_live_port_and_token() {
        let s = steps(44757, Some("abc123"));
        let all: String = s.iter().filter_map(|x| x.command.clone()).collect::<Vec<_>>().join("\n");
        assert!(all.contains("http://127.0.0.1:44757/mcp"));
        assert!(all.contains("LOCAL_TOKEN=abc123 LOCAL_PORT=44757"));
        assert!(!all.contains("YOUR_TOKEN"));
    }

    #[test]
    fn missing_token_shows_a_marker_not_an_empty_value() {
        for t in [None, Some("")] {
            let all: String = steps(44755, t).iter().filter_map(|x| x.command.clone()).collect();
            assert!(all.contains("LOCAL_TOKEN=YOUR_TOKEN "));
        }
    }

    #[test]
    fn every_step_explains_itself() {
        for s in steps(44755, None) {
            assert!(!s.title.is_empty() && !s.body.is_empty());
        }
    }
}
