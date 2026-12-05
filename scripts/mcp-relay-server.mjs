#!/usr/bin/env node
/**
 * Standalone Rustudio MCP relay for a public host (no web app files served).
 *
 * The app dials out to `wss://<host>/__mcp_ws`; AI clients (Claude's custom
 * connector, Claude Code, Inspector) talk to `https://<host>/__mcp/<session>`.
 * Same relay code as `serve-web.mjs`, only the MCP routes plus `/healthz`.
 *
 *   PORT                 listen port (default 8788; most hosts set it)
 *   HOST                 bind address (default 0.0.0.0)
 *   MCP_PUBLIC_ORIGIN    the public https origin, e.g. https://my-relay.example.com
 *                        (set it when a proxy hides the real host; used in the
 *                        links the relay hands out)
 *   MCP_MAX_SESSIONS, MCP_MAX_WS_PER_IP, MCP_ALLOWED_ORIGINS   see mcp-relay.mjs
 *
 * Run:  node scripts/mcp-relay-server.mjs      (Node 18+, no npm install)
 *
 * The relay keeps sessions in memory: a restart drops pairings, and the app
 * reconnects by itself. Anyone who can reach this host can open a session, but
 * a session is only usable with the app's MCP token (or an OAuth approval).
 */
import http from "node:http";
import { createMcpRelay } from "./mcp-relay.mjs";

const PORT = Number(process.env.PORT || 8788);
const HOST = process.env.HOST || "0.0.0.0";

const relay = createMcpRelay({
  publicOrigin: process.env.MCP_PUBLIC_ORIGIN || undefined,
});

// One line per request so a failing connector can be traced from Termux.
// Never logs tokens, headers or bodies; the session id is cut to 4 chars.
const maskPath = (p) => p.replace(/(\/__mcp\/)([A-Za-z0-9_-]{4})[A-Za-z0-9_-]*/, "$1$2…");
function logRequest(req, res, urlPath) {
  const t0 = Date.now();
  const hasAuth = Boolean(req.headers.authorization || req.headers["x-api-key"] || req.headers["api-key"] || req.headers["x-auth-token"]);
  const stamp = () => new Date().toISOString().slice(11, 19);
  const quiet = urlPath === "/healthz" || urlPath === "/favicon.ico" || urlPath === "/__mcp_oauth/status";
  const isMcp = urlPath.startsWith("/__mcp/");
  const label = `${req.method} ${maskPath(urlPath)}`;
  if (isMcp && !quiet) {
    const ua = String(req.headers["user-agent"] || "-").slice(0, 40);
    console.log(`${stamp()} ${label} <- in (auth header: ${hasAuth ? "yes" : "no"}, ua: ${ua})`);
  }
  let done = false;
  res.on("finish", () => {
    done = true;
    if (quiet) return;
    console.log(
      `${stamp()} ${label} -> ${res.statusCode} (${Date.now() - t0} ms, auth header: ${hasAuth ? "yes" : "no"})`,
    );
  });
  res.on("close", () => {
    if (done || quiet) return;
    console.log(`${stamp()} ${label} -> closed before answer (${Date.now() - t0} ms)`);
  });
}

const server = http.createServer((req, res) => {
  const urlPath = (req.url || "/").split("?")[0];
  logRequest(req, res, urlPath);
  if (urlPath === "/healthz" || urlPath === "/") {
    res.writeHead(200, { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "no-store" });
    res.end("rustudio mcp relay ok\n");
    return;
  }
  relay
    .handleHttp(req, res)
    .then((handled) => {
      if (!handled && !res.headersSent) {
        res.writeHead(404, { "Content-Type": "text/plain; charset=utf-8" });
        res.end("not found\n");
      }
    })
    .catch((err) => {
      if (!res.headersSent) {
        res.writeHead(500, { "Content-Type": "text/plain; charset=utf-8" });
        res.end(`MCP relay error: ${err?.message || err}\n`);
      }
    });
});

server.on("upgrade", (req, socket, head) => {
  if (!relay.handleUpgrade(req, socket, head)) {
    socket.write("HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n");
    socket.destroy();
  }
});

server.listen(PORT, HOST, () => {
  console.log(`rustudio mcp relay listening on ${HOST}:${PORT}`);
});

function shutdown() {
  relay.close();
  server.close(() => process.exit(0));
  setTimeout(() => process.exit(0), 2000).unref();
}
process.on("SIGTERM", shutdown);
process.on("SIGINT", shutdown);
