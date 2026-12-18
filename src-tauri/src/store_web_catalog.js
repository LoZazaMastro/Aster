(() => {
  if (top !== self || location.protocol !== "https:") return;
  const gog = location.hostname === "www.gog.com" && /^\/(?:[a-z]{2}\/)?account\b/.test(location.pathname);
  const battle = location.hostname === "account.battle.net" && !/^\/(?:login|oauth2|api)\//.test(location.pathname);
  if (!gog && !battle) return;
  let outcome = { state: "loading" };
  let started = false;
  let retryAfter = 0;
  async function json(path) {
    const response = await fetch(path, {credentials:"same-origin", redirect:"error", headers:{Accept:"application/json"}, signal:AbortSignal.timeout(20000)});
    if (!response.ok) throw Error(response.status === 401 ? "login" : "error");
    return response.json();
  }
  async function collect() {
    const games = [];
    if (battle) {
      const status = await json("/api/");
      if (status?.authenticated === false) throw Error("login");
      if (status?.authenticated !== true) throw Error("error");
      const [modern, classic] = await Promise.all([json("/api/games-and-subs"),json("/api/classic-games")]);
      if (!Array.isArray(modern.gameAccounts) || !Array.isArray(classic.classicGames)) throw Error("error");
      for (const game of modern.gameAccounts) {
        if (Number.isSafeInteger(game.titleId) && typeof game.localizedGameName === "string")
          games.push({ id:String(game.titleId), title:game.localizedGameName });
      }
      for (const game of classic.classicGames) {
        if (typeof game.localizedGameName === "string" && typeof game.regionalGameFranchiseIconFilename === "string")
          games.push({id:"classic", title:game.localizedGameName, series:game.regionalGameFranchiseIconFilename});
      }
    } else {
      for (let page=1;page<=250;page++) {
        const data=await json("/account/getFilteredProducts?mediaType=1&page="+page);
        if (!Array.isArray(data.products) || !Number.isInteger(data.totalPages) || data.totalPages<0 || data.totalPages>250) throw Error("error");
        for(const game of data.products) {
          if (game.worksOn?.Windows === false || game.worksOn?.windows === false) continue;
          if (!Number.isSafeInteger(game.id) || typeof game.title !== "string") throw Error("error");
          games.push({id:String(game.id),title:game.title,cover:typeof game.image==="string"?game.image:null});
        }
        if(page>=data.totalPages) break;
      }
    }
    outcome={state:"ready",games};
  }
  Object.defineProperty(window,"__asterStoreCatalog",{value:()=>{
    if (!started || (outcome.state === "login" && Date.now() >= retryAfter)) {
      started = true;
      outcome = { state: "loading" };
      collect().catch(e => { retryAfter = Date.now() + 3000; outcome = { state: e.message === "login" ? "login" : "error" }; });
    }
    return outcome;
  }});
})()