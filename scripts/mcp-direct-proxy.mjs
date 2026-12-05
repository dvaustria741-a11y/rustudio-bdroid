#!/usr/bin/env node
/**
 * Plain HTTP front for Rustudio's local MCP server, for tunnels that cannot
 * carry the relay's WebSocket (tunnelmole, ngrok free plans without ws, etc).
 *
 * Claude -> https://<tunnel>/mcp  (token in x-api-key)  ->  this proxy
 *        -> http://127.0.0.1:<LOCAL_PORT>/mcp (token in Authorization)
 *
 *   LOCAL_TOKEN   the Bearer token shown in Rustudio, MCP, General (required)
 *   LOCAL_PORT    Rustudio's local MCP port (default 44755; see Connect tab)
 *   PORT          listen port (default 8789)
 *
 * Run:  LOCAL_TOKEN=... node scripts/mcp-direct-proxy.mjs
 * No OAuth here: the client must send LOCAL_TOKEN in x-api-key, api-key,
 * x-auth-token or Authorization: Bearer. The token is never logged.
 */
import http from "node:http";
import crypto from "node:crypto";

const LOCAL_TOKEN = process.env.LOCAL_TOKEN || "";
const LOCAL_PORT = Number(process.env.LOCAL_PORT || 44755);
const PORT = Number(process.env.PORT || 8789);
const HOST = process.env.HOST || "0.0.0.0";
const MAX_BODY = 8 * 1024 * 1024;

if (!LOCAL_TOKEN) {
  console.error("LOCAL_TOKEN is required (the Bearer token from Rustudio's MCP window)");
  process.exit(1);
}

const same = (a, b) => {
  const x = crypto.createHash("sha256").update(a).digest();
  const y = crypto.createHash("sha256").update(b).digest();
  return crypto.timingSafeEqual(x, y);
};

function clientToken(req) {
  const auth = req.headers.authorization;
  if (typeof auth === "string" && auth) return auth.replace(/^Bearer\s+/i, "").trim();
  for (const n of ["x-api-key", "api-key", "x-auth-token"]) {
    const v = req.headers[n];
    if (typeof v === "string" && v.trim()) return v.trim();
  }
  return "";
}

const cors = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Methods": "GET, POST, DELETE, OPTIONS",
  "Access-Control-Allow-Headers": "Authorization, Content-Type, Accept, Mcp-Session-Id, Mcp-Protocol-Version, X-Api-Key",
  "Access-Control-Expose-Headers": "Mcp-Session-Id, Mcp-Protocol-Version",
};

const stamp = () => new Date().toISOString().slice(11, 19);

function readBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    req.on("data", (c) => {
      size += c.length;
      if (size > MAX_BODY) {
        reject(new Error("body too large"));
        req.destroy();
        return;
      }
      chunks.push(c);
    });
    req.on("end", () => resolve(Buffer.concat(chunks)));
    req.on("error", reject);
  });
}

const server = http.createServer(async (req, res) => {
  const path = (req.url || "/").split("?")[0];
  const t0 = Date.now();
  let label = `${req.method} ${path.slice(0, 24)}`;
  res.on("close", () => console.log(`${stamp()} ${label} -> ${res.statusCode} (${Date.now() - t0} ms)`));

  if (req.method === "OPTIONS") {
    res.writeHead(204, cors);
    res.end();
    return;
  }
  if (path === "/healthz" || (path === "/" && req.method === "GET")) {
    res.writeHead(200, { "Content-Type": "text/plain" });
    res.end("rustudio direct proxy ok\n");
    return;
  }
  if (!(path === "/" || path === "/mcp" || path.startsWith("/mcp/") || path.startsWith("/__mcp/"))) {
    res.writeHead(404, cors);
    res.end("not found\n");
    return;
  }
  const given = clientToken(req);
  if (!given || !same(given, LOCAL_TOKEN)) {
    res.writeHead(401, { "Content-Type": "application/json", ...cors });
    res.end(JSON.stringify({ error: "missing or wrong token (x-api-key or Authorization: Bearer)" }));
    return;
  }

  let body = Buffer.alloc(0);
  try {
    if (req.method === "POST") body = await readBody(req);
  } catch {
    res.writeHead(413, cors);
    res.end();
    return;
  }
  if (body.length) {
    try {
      const m = JSON.parse(body.toString("utf8"));
      label += ` ${m.method || "(reply)"}${m.method === "tools/call" ? " " + String(m.params?.name || "").slice(0, 40) : ""}`;
    } catch {
      /* not json: forward anyway */
    }
  }

  const headers = { Authorization: `Bearer ${LOCAL_TOKEN}`, "Content-Length": body.length };
  for (const n of ["content-type", "accept", "mcp-session-id", "mcp-protocol-version"]) {
    if (req.headers[n]) headers[n] = req.headers[n];
  }
  const up = http.request(
    { host: "127.0.0.1", port: LOCAL_PORT, path: "/mcp", method: req.method, headers },
    (ur) => {
      const out = { ...cors };
      for (const n of ["content-type", "mcp-session-id", "mcp-protocol-version", "cache-control"]) {
        if (ur.headers[n]) out[n] = ur.headers[n];
      }
      res.writeHead(ur.statusCode || 502, out);
      ur.pipe(res);
    },
  );
  up.on("error", (e) => {
    console.log(`${stamp()} ${label} upstream error: ${e.code || e.message}`);
    if (!res.headersSent) {
      res.writeHead(502, { "Content-Type": "application/json", ...cors });
      res.end(JSON.stringify({ error: `local MCP server unreachable on 127.0.0.1:${LOCAL_PORT}: ${e.message}` }));
    } else res.destroy();
  });
  res.on("close", () => up.destroy());
  up.end(body);
});

server.listen(PORT, HOST, () => console.log(`rustudio direct proxy on ${HOST}:${PORT} -> 127.0.0.1:${LOCAL_PORT}/mcp`));
process.on("SIGINT", () => process.exit(0));
process.on("SIGTERM", () => process.exit(0));
