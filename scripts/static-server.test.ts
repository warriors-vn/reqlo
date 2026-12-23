import { spawn, type ChildProcess } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

let dir: string;
let server: ChildProcess;
let port: number;

/** Over a raw socket: fetch and http.request normalize the very paths under test. */
function rawGet(path: string): Promise<string> {
  return new Promise((resolve, reject) => {
    let data = "";
    const socket = connect(port, "127.0.0.1", () =>
      socket.write(`GET ${path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n`),
    );
    socket.on("data", (chunk) => (data += chunk));
    socket.on("end", () => resolve(data.split("\r\n", 1)[0]));
    socket.on("error", reject);
  });
}

beforeAll(async () => {
  dir = mkdtempSync(join(tmpdir(), "reqlo-server-"));
  mkdirSync(join(dir, "client"));
  writeFileSync(join(dir, "client", "_shell.html"), "<html></html>");
  copyFileSync("server/static-server.mjs", join(dir, "static-server.mjs"));
  writeFileSync(
    join(dir, "proxy-handler.mjs"),
    "export const handleProxyRequest = async () => new Response(null);",
  );
  server = spawn(process.execPath, [join(dir, "static-server.mjs")], {
    env: { ...process.env, PORT: "0", HOST: "127.0.0.1", REQLO_CLIENT_DIR: join(dir, "client") },
  });
  port = await new Promise<number>((resolve, reject) => {
    server.stdout!.on("data", (chunk) => {
      const match = /127\.0\.0\.1:(\d+)/.exec(String(chunk));
      if (match) resolve(Number(match[1]));
    });
    server.once("exit", (code) => reject(new Error(`server exited with ${code}`)));
  });
});

afterAll(() => {
  server?.kill();
  rmSync(dir, { recursive: true, force: true });
});

describe("static-server", () => {
  it("answers an unparseable path with 400 and keeps serving", async () => {
    expect(await rawGet("//")).toContain("400");
    expect(await rawGet("/")).toContain("200");
    expect(server.exitCode).toBeNull();
  });
});
