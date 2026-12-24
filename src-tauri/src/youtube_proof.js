// Proof-of-origin tokens for YouTube, made in a hidden page on www.youtube.com the way YouTube's
// own web player makes them. The steps follow BgUtils by LuanRT (MIT): ask YouTube for the
// BotGuard challenge, run it, trade its answer for an integrity token, then mint one token per
// identifier. Aster polls the results through `take`; nothing here talks to Aster directly.
(() => {
  if (window.__asterProof) return;
  // The request key and API key are the public ones the YouTube web player sends.
  const REQUEST_KEY = "O43z0dpjhgX20SCx4KAo";
  const API_KEY = "AIzaSyDyT5W0Jh49F30Pqqtyfdf7pDLFKLJoAnw";
  const INTEGRITY = "https://jnn-pa.googleapis.com/$rpc/google.internal.waa.v1.Waa/GenerateIT";
  const results = {};
  let mintBytes = null;

  const fromBase64 = text => {
    const plain = text.replace(/-/g, "+").replace(/_/g, "/").replace(/\./g, "=");
    return Uint8Array.from(atob(plain), ch => ch.charCodeAt(0));
  };
  const toWebsafe = bytes => {
    let raw = "";
    for (const byte of bytes) raw += String.fromCharCode(byte);
    return btoa(raw).replace(/\+/g, "-").replace(/\//g, "_");
  };
  const json = async response => {
    if (!response.ok) throw new Error("HTTP " + response.status);
    return response.json();
  };

  function loadInterpreter(challenge) {
    if (window[challenge.globalName]) return Promise.resolve();
    const wrapped = challenge.interpreterUrl && challenge.interpreterUrl.privateDoNotAccessOrElseTrustedResourceUrlWrappedValue;
    if (typeof wrapped !== "string") return Promise.reject(new Error("no interpreter"));
    const source = new URL(wrapped.startsWith("//") ? "https:" + wrapped : wrapped);
    // Only Google's own script hosts; anything else is not the challenge YouTube means.
    if (source.protocol !== "https:" || !/(^|\.)(google|youtube)\.com$/.test(source.hostname)) {
      return Promise.reject(new Error("unexpected interpreter host"));
    }
    return new Promise((done, fail) => {
      const script = document.createElement("script");
      script.src = source.href;
      script.onload = done;
      script.onerror = () => fail(new Error("interpreter did not load"));
      (document.head || document.documentElement).appendChild(script);
    });
  }

  function runChallenge(challenge) {
    const vm = window[challenge.globalName];
    if (!vm || typeof vm.a !== "function") throw new Error("no BotGuard");
    const ignore = () => {};
    const log = { logEvent: ignore, incrementClientErrorCount: ignore, recordPayloadSize: ignore, recordLatency: ignore, incrementEventCount: ignore };
    return new Promise((done, fail) => {
      try {
        vm.a(challenge.program, snapshot => done(snapshot), true, undefined, ignore, [[], []], undefined, false, log);
      } catch (error) {
        fail(error);
      }
    });
  }

  async function start() {
    mintBytes = null;
    const att = await json(await fetch("/youtubei/v1/att/get?prettyPrint=false", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        context: { client: { clientName: "WEB", clientVersion: "2.20260817.01.00", hl: "en" } },
        engagementType: "ENGAGEMENT_TYPE_UNBOUND",
      }),
    }));
    const visitor = att && att.responseContext && att.responseContext.visitorData;
    const challenge = att && att.bgChallenge;
    if (typeof visitor !== "string" || !visitor) throw new Error("no visitor data");
    if (!challenge || typeof challenge.program !== "string" || typeof challenge.globalName !== "string") throw new Error("no challenge");
    await loadInterpreter(challenge);
    const snapshot = await runChallenge(challenge);
    const signals = [];
    const answer = await new Promise(done => snapshot(done, [undefined, undefined, signals, undefined]));
    if (typeof answer !== "string" || !answer) throw new Error("no BotGuard answer");
    const integrity = await json(await fetch(INTEGRITY, {
      method: "POST",
      headers: { "content-type": "application/json+protobuf", "x-goog-api-key": API_KEY, "x-user-agent": "grpc-web-javascript/0.1" },
      body: JSON.stringify([REQUEST_KEY, answer]),
    }));
    if (!Array.isArray(integrity) || typeof integrity[0] !== "string") throw new Error("no integrity token");
    if (typeof signals[0] !== "function") throw new Error("no minter");
    const mint = await signals[0](fromBase64(integrity[0]));
    if (typeof mint !== "function") throw new Error("no minter");
    mintBytes = mint;
    return { visitor, ttl: Number(integrity[1]) || 0, gvs: await mintFor(visitor) };
  }

  async function mintFor(identifier) {
    if (!mintBytes) throw new Error("not started");
    const bytes = await mintBytes(new TextEncoder().encode(identifier));
    if (!ArrayBuffer.isView(bytes) || !bytes.byteLength) throw new Error("empty token");
    return toWebsafe(new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength));
  }

  const run = (ticket, job) => {
    results[ticket] = null;
    Promise.resolve().then(job).then(
      value => { results[ticket] = { value }; },
      error => { results[ticket] = { error: String((error && error.message) || error).slice(0, 200) }; },
    );
  };
  window.__asterProof = {
    start: ticket => run(ticket, start),
    mint: (ticket, identifier) => run(ticket, () => mintFor(identifier)),
    take: ticket => {
      const result = results[ticket];
      if (result) delete results[ticket];
      return result || null;
    },
  };
})();
