// Wait until the artifact service accepts a connection, for at most
// `wait-seconds` (#680). action.yml says why this is a JavaScript action.
//
// Any HTTP answer ends the wait, because only reachability is asked. Whatever
// happens it exits 0: the upload that follows is the only verdict.
"use strict";

const http = require("node:http");
const https = require("node:https");

const DEFAULT_SECONDS = 120;
const LONGEST_ATTEMPT_MS = 10_000;
const LONGEST_PAUSE_MS = 10_000;

const say = (text) => console.log(`${new Date().toISOString()} ${text}`);
const pause = (ms) => new Promise((done) => setTimeout(done, ms));

function bound() {
  const given = (process.env["INPUT_WAIT-SECONDS"] ?? "").trim();
  if (/^\d+$/.test(given)) return Number(given);
  say(`wait-seconds is '${given}', not a whole number of seconds: waiting up to ${DEFAULT_SECONDS} s`);
  return DEFAULT_SECONDS;
}

// One request. Resolves to the HTTP status, and rejects with the reason there was none.
function ask(url, ms) {
  return new Promise((answered, failed) => {
    const client = url.protocol === "https:" ? https : http;
    const request = client.get(url, { agent: false }, (response) => {
      clearTimeout(limit);
      response.destroy();
      answered(response.statusCode);
    });
    const limit = setTimeout(() => request.destroy(new Error(`no answer in ${ms} ms`)), ms);
    request.on("error", (error) => {
      clearTimeout(limit);
      failed(error);
    });
  });
}

async function main() {
  const seconds = bound();
  const address = process.env.ACTIONS_RESULTS_URL;
  if (!address) {
    say("ACTIONS_RESULTS_URL is not set, so there is no address to wait for");
    return;
  }
  // The origin alone: a path or a query is not needed, and could hold a secret.
  const url = new URL(new URL(address).origin);
  const start = performance.now();
  const left = () => seconds * 1000 - (performance.now() - start);
  for (let attempt = 1, delay = 1000; ; attempt += 1, delay = Math.min(delay * 2, LONGEST_PAUSE_MS)) {
    try {
      const status = await ask(url, Math.max(1, Math.min(LONGEST_ATTEMPT_MS, Math.ceil(left()))));
      say(`the artifact service ${url.origin} answered HTTP ${status} on attempt ${attempt}`);
      return;
    } catch (error) {
      const reason = [error.code, error.message].filter(Boolean).join(": ");
      say(`the artifact service ${url.origin} did not answer attempt ${attempt}: ${reason}`);
    }
    if (left() > 0) await pause(Math.min(delay, left()));
    if (left() <= 0) {
      say(`the artifact service ${url.origin} did not answer within ${seconds} s: the upload runs anyway, and is the verdict`);
      return;
    }
  }
}

main().catch((error) => say(`the wait stopped, and the upload runs anyway: ${error.message}`));
