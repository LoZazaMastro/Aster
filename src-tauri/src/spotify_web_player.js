(cmd => {
  // Spotify's own web player, in a page nobody sees: Aster presses its buttons and reads what it plays.
  if (location.origin !== "https://open.spotify.com") return null;
  if (document.querySelector("[data-testid=login-button]")) return {signedOut: true};

  // The sound of the page goes through Aster's equalizer and surround mix, as the local player's
  // does (musicEqualizer.ts, themeMix.ts), and a gate closes it the moment a track ends: what the
  // page plays next by itself is never heard. Kept on the page between one command and the next;
  // what is installed once (the listeners, the hook) uses only this object.
  const S = window.__asterSound || (window.__asterSound = {ends: 0, loads: 0, shut: false, loop: false, armed: false, reopen: false,
    eq: null, eqKey: "null", layout: 0, width: 2, made: "", nodes: [], routed: false, error: null});
  const FREQUENCIES = [63, 125, 250, 500, 1000, 2000, 4000, 8000, 12000];
  if (!S.take) {
    S.gate = open => {
      S.shut = !open;
      if (S.routed) {
        S.door.gain.cancelScheduledValues(0);
        S.door.gain.value = open ? 1 : 0;
      } else if (S.el) {
        // Without the mix the element itself is silenced, and only un-silenced if Aster did it.
        if (!open && !S.el.muted) { S.el.muted = true; S.silenced = true; }
        else if (open && S.silenced) { S.el.muted = false; S.silenced = false; }
      }
    };
    S.tune = () => {
      if (!S.ctx) return;
      const gains = S.eq || FREQUENCIES.map(() => 0);
      const now = S.ctx.currentTime;
      const set = (param, value) => { param.cancelScheduledValues(now); param.setTargetAtTime(value, now, .012); };
      set(S.preamp.gain, 10 ** (-Math.max(0, ...gains) / 20));
      S.filters.forEach((filter, index) => set(filter.gain, gains[index]));
    };
    // Stereo as it is, or the local player's surround: centre .5L+.5R, LFE low-passed at 112 Hz
    // from .35L+.35R, rear and side copies high-passed at the same 112 Hz.
    S.spread = () => {
      const ctx = S.ctx;
      if (!ctx) return;
      const out = ctx.destination;
      const layout = (S.layout === 6 || S.layout === 8) && S.width >= S.layout && out.maxChannelCount >= S.width ? S.layout : 0;
      const made = layout + ":" + (layout ? S.width : 2);
      if (S.made === made) return;
      S.made = made;
      S.tap.disconnect();
      S.nodes.splice(0).forEach(node => node.disconnect());
      try {
        if (!layout) throw null;
        out.channelCount = S.width;
        out.channelInterpretation = "discrete";
        const input = ctx.createGain();
        input.channelCount = 2;
        input.channelCountMode = "explicit";
        const stereo = ctx.createChannelSplitter(2), outputs = ctx.createChannelMerger(layout), upper = ctx.createChannelSplitter(2);
        const low = ctx.createBiquadFilter(), high = ctx.createBiquadFilter();
        low.type = "lowpass"; low.frequency.value = 112;
        high.type = "highpass"; high.frequency.value = 112;
        S.nodes.push(input, stereo, outputs, upper, low, high);
        S.tap.connect(input).connect(stereo);
        input.connect(high).connect(upper);
        stereo.connect(outputs, 0, 0);
        stereo.connect(outputs, 1, 1);
        const send = (from, to, level, end = outputs, source = upper) => {
          const branch = ctx.createGain();
          branch.gain.value = level;
          S.nodes.push(branch);
          source.connect(branch, from);
          branch.connect(end, 0, to);
        };
        send(0, 2, .5); send(1, 2, .5);
        send(0, 0, .35, low, stereo); send(1, 0, .35, low, stereo);
        low.connect(outputs, 0, 3);
        send(0, 4, layout === 6 ? .9 : .75); send(1, 5, layout === 6 ? .9 : .75);
        if (layout === 8) { send(0, 6, .9); send(1, 7, .9); }
        outputs.connect(out);
      } catch (error) {
        if (error) S.error = String(error);
        S.nodes.splice(0).forEach(node => node.disconnect());
        S.tap.disconnect();
        try { out.channelCount = Math.min(2, out.maxChannelCount); out.channelInterpretation = "speakers"; } catch {}
        S.tap.connect(out);
        S.made = "0:2";
      }
    };
    S.route = el => {
      try {
        if (!S.ctx) {
          const ctx = new AudioContext();
          const preamp = ctx.createGain(), door = ctx.createGain(), tap = ctx.createAnalyser();
          const filters = FREQUENCIES.map(frequency => {
            const filter = ctx.createBiquadFilter();
            filter.type = "peaking"; filter.frequency.value = frequency; filter.Q.value = 1.4; filter.gain.value = 0;
            return filter;
          });
          tap.fftSize = 1024;
          tap.smoothingTimeConstant = .75;
          [preamp, ...filters, door, tap].reduce((from, to) => (from.connect(to), to));
          Object.assign(S, {ctx, preamp, filters, door, tap, bins: new Uint8Array(tap.frequencyBinCount)});
          S.tune();
          S.spread();
        }
        const ctx = S.ctx;
        // Only a mix that runs takes the sound: one the browser keeps asleep would silence it.
        const wire = () => {
          if (ctx.state !== "running" || S.el !== el || S.wired === el) return;
          S.wired = el;
          try {
            ctx.createMediaElementSource(el).connect(S.preamp);
            S.routed = true;
            S.door.gain.value = S.shut ? 0 : 1;
            if (S.silenced) { el.muted = false; S.silenced = false; }
          } catch (error) { S.error = String(error); }
        };
        if (ctx.state === "running") wire();
        else { ctx.addEventListener("statechange", wire); ctx.resume().catch(() => {}); }
      } catch (error) { S.error = String(error); }
    };
    // The element that plays the music is not in the page: it is met when the player starts it.
    S.take = el => {
      if (el === S.el || (el.loop && el.muted) || !(el instanceof HTMLMediaElement)) return;
      S.el = el;
      S.routed = false;
      S.silenced = false;
      el.addEventListener("ended", () => { S.ends++; if (!S.loop) S.gate(false); });
      el.addEventListener("loadstart", () => { S.loads++; if (S.armed) { S.armed = false; S.gate(true); } });
      el.addEventListener("seeked", () => { if (S.reopen) { S.reopen = false; S.gate(true); } });
      S.route(el);
    };
    const play = HTMLMediaElement.prototype.play;
    HTMLMediaElement.prototype.play = function () {
      try { S.take(this); } catch {}
      return play.apply(this, arguments);
    };
  }
  if (S.ctx && S.ctx.state !== "running") S.ctx.resume().catch(() => {});
  if (cmd.wish) {
    S.loop = !!cmd.wish.loop;
    const eq = Array.isArray(cmd.wish.eq) && cmd.wish.eq.length === FREQUENCIES.length ? cmd.wish.eq.map(Number) : null;
    const key = JSON.stringify(eq);
    if (key !== S.eqKey) { S.eqKey = key; S.eq = eq; S.tune(); }
    S.layout = Number(cmd.wish.layout) || 0;
    S.width = Number(cmd.wish.width) || 2;
    S.spread();
  }

  const LEFT = "data-aster-left";
  const toggle = document.querySelector("[data-testid=control-button-playpause]");
  const starts = () => [...document.querySelectorAll("main [data-testid=action-bar-row] [data-testid=play-button]")];
  // The start button of the page now shown: the one of the page left behind is marked before leaving.
  const start = () => starts().find(button => !button.hasAttribute(LEFT));
  const page = (location.pathname.match(/\/track\/([A-Za-z0-9]{22})\/?$/) || [])[1] || null;
  const slide = (input, value) => {
    if (!input) return false;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, String(value));
    input.dispatchEvent(new Event("input", {bubbles: true}));
    input.dispatchEvent(new Event("change", {bubbles: true}));
    return true;
  };
  const progress = document.querySelector("[data-testid=playback-progressbar] input");
  const loudness = document.querySelector("[data-testid=volume-bar] input");
  const meta = navigator.mediaSession && navigator.mediaSession.metadata;
  // Told two ways, neither in the page's language: the tab's title names the track only while it
  // plays, and the button shows the two bars of a pause instead of the triangle.
  const icon = toggle?.querySelector("svg path")?.getAttribute("d") || "";
  const playing = !!meta && (document.title.startsWith(meta.title + " \u2022 ") || icon.startsWith("M2.7 1a"));
  switch (cmd.do) {
    case "go": {
      const loads = S.el ? S.loads : null;
      if (page === cmd.id && start()) {
        // The same track again: from its beginning, heard again once it is there.
        const sought = !!S.el && slide(progress, 0);
        if (sought) {
          S.reopen = true;
          setTimeout(() => { if (S.reopen) { S.reopen = false; S.gate(true); } }, 600);
        }
        return {same: true, sought, loads};
      }
      for (const button of starts()) button.setAttribute(LEFT, "");
      // What the player loads next is the track asked for: the gate opens with it.
      S.armed = !!S.el;
      history.pushState({}, "", "/track/" + cmd.id);
      window.dispatchEvent(new PopStateEvent("popstate", {state: {}}));
      return {went: true, loads};
    }
    case "press": {
      const button = start();
      if (!button || page !== cmd.id) return {pressed: false};
      button.click();
      return {pressed: true};
    }
    case "toggle": {
      if (!toggle || (cmd.want !== undefined && cmd.want === playing)) return {pressed: false};
      toggle.click();
      return {pressed: true};
    }
    case "open": S.armed = false; S.reopen = false; S.gate(true); return {done: true};
    case "seek": return {done: slide(progress, Math.max(0, Math.round(cmd.ms)))};
    case "volume": return {done: slide(loudness, Math.min(1, Math.max(0, cmd.level)))};
    case "levels": {
      // As readMusicLevels of the local player reads them.
      if (!S.routed || S.shut || !S.el || S.el.paused) return {levels: null};
      S.tap.getByteFrequencyData(S.bins);
      const hz = S.ctx.sampleRate / S.tap.fftSize;
      const band = (from, to) => {
        const first = Math.max(1, Math.ceil(from / hz)), last = Math.min(S.bins.length, Math.ceil(to / hz));
        let squares = 0, peak = 0;
        for (let i = first; i < last; i++) { const sample = S.bins[i] / 255; squares += sample * sample; peak = Math.max(peak, sample); }
        return .56 * peak + .44 * Math.sqrt(squares / Math.max(1, last - first));
      };
      const bass = band(30, 250), mid = band(250, 2800), treble = band(2800, 10000);
      return {levels: {bass, mid, treble, energy: Math.max(.64 * Math.max(bass, mid, treble), bass * .42 + mid * .4 + treble * .18)}};
    }
  }
  // The page repeats its one track: at its end it starts the same again behind the closed gate,
  // never a track of its own choosing, and with «repeat one» in Aster it simply goes on.
  const repeat = document.querySelector("[data-testid=control-button-repeat]");
  const looping = repeat?.getAttribute("aria-checked") === "mixed";
  if (S.el && repeat && !repeat.disabled && !looping && !(performance.now() - S.repeated < 700)) {
    S.repeated = performance.now();
    repeat.click();
  }
  const seconds = text => {
    const parts = (text || "").trim().split(":").map(Number);
    if (!parts.length || parts.length > 3 || parts.some(part => !Number.isFinite(part))) return null;
    return parts.reduce((total, part) => total * 60 + part, 0);
  };
  const art = meta ? [...(meta.artwork || [])].filter(image => (image.src || "").startsWith("https://i.scdn.co/image/"))
    .sort((a, b) => parseInt(b.sizes) - parseInt(a.sizes))[0] : null;
  const exact = S.el && Number.isFinite(S.el.duration) && S.el.duration > 0;
  return {
    ready: !!toggle,
    page,
    shown: !!start() && !!document.querySelector("main h1"),
    playing,
    title: meta?.title || "",
    artist: meta?.artist || "",
    album: meta?.album || "",
    art: art ? art.src : null,
    position: exact ? S.el.currentTime : seconds(document.querySelector("[data-testid=playback-position]")?.textContent),
    duration: exact ? S.el.duration : progress ? Number(progress.max) / 1000 : null,
    volume: loudness ? Number(loudness.value) : null,
    hooked: !!S.el,
    routed: S.routed,
    looping,
    ends: S.ends,
    loads: S.el ? S.loads : null,
    sound: S.ctx ? S.ctx.state + " " + S.ctx.sampleRate + " Hz " + S.made : null,
    error: S.error,
  };
})
