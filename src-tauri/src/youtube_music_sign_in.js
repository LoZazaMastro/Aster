(() => {
  if (location.origin === "https://consent.youtube.com") return "consent";
  if (location.origin !== "https://music.youtube.com") return null;

  const loggedIn = window.ytcfg?.get?.("LOGGED_IN");
  if (loggedIn === true) return "connected";
  if (loggedIn === false && document.querySelector("ytmusic-app ytmusic-nav-bar")) return "signed-out";
  return null;
})()
