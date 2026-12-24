(async (id, timestamp) => {
  // The service's own player, asked for one track from inside the signed-in page the way the page asks it.
  // The visitor and the account's place go with the answer: the TV player is asked with the same ones.
  if (location.origin !== "https://music.youtube.com") return { failed: "origin" };
  const config = window.ytcfg;
  const context = structuredClone(config?.get?.("INNERTUBE_CONTEXT") ?? null);
  if (!context?.client) return { failed: "context" };
  Object.assign(context.client, { hl: "en", timeZone: "UTC", utcOffsetMinutes: 0 });
  const visitor = config.get("VISITOR_DATA") ?? context.client.visitorData ?? null;
  const index = String(config.get("SESSION_INDEX") ?? 0);
  const headers = {
    "Content-Type": "application/json", "X-YouTube-Client-Name": "67",
    "X-YouTube-Client-Version": context.client.clientVersion, ...(visitor ? { "X-Goog-Visitor-Id": visitor } : {}),
  };
  const secret = document.cookie.split("; ").map((part) => part.split("=")).find(([name]) => name === "SAPISID" || name === "__Secure-3PAPISID")?.[1];
  if (!secret) return { failed: "signed out", visitor, index };
  const at = Math.floor(Date.now() / 1000);
  const digest = await crypto.subtle.digest("SHA-1", new TextEncoder().encode(at + " " + secret + " " + location.origin));
  headers.Authorization = "SAPISIDHASH " + at + "_" + [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  headers["X-Origin"] = location.origin;
  headers["X-Goog-AuthUser"] = index;
  const response = await fetch("/youtubei/v1/player?prettyPrint=false", {
    method: "POST", credentials: "include", headers,
    body: JSON.stringify({
      context, videoId: id, contentCheckOk: true, racyCheckOk: true,
      playbackContext: { contentPlaybackContext: { html5Preference: "HTML5_PREF_WANTS", signatureTimestamp: timestamp } },
    }),
  });
  if (!response.ok) return { failed: "http " + response.status, visitor, index };
  const answer = await response.json();
  return { visitor, index, answer: {
    playabilityStatus: { status: answer.playabilityStatus?.status },
    videoDetails: { videoId: answer.videoDetails?.videoId, title: answer.videoDetails?.title, lengthSeconds: answer.videoDetails?.lengthSeconds },
    streamingData: { adaptiveFormats: (answer.streamingData?.adaptiveFormats ?? []).filter((format) => String(format.mimeType ?? "").startsWith("audio/"))
      .map(({ itag, mimeType, bitrate, url, signatureCipher, contentLength, audioTrack, drmFamilies }) => ({ itag, mimeType, bitrate, url, signatureCipher, contentLength, audioTrack, drmFamilies })) },
  } };
})
