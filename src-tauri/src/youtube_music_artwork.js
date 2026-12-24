(...candidates) => {
  let best = null;
  let pixels = -1;
  for (const candidate of candidates.flat()) {
    const value = typeof candidate === "string" ? candidate : candidate?.url ?? candidate?.src;
    if (!value) continue;
    try {
      const url = new URL(value, location.origin);
      // The service's own pictures: the covers, and the ones it draws for a mix and for its lists.
      const own = /(^|\.)(ytimg\.com|googleusercontent\.com|ggpht\.com)$/.test(url.hostname)
        || url.hostname === "music.youtube.com" && url.pathname.startsWith("/image/")
        || url.hostname === "www.gstatic.com" && url.pathname.startsWith("/youtube/media/");
      if (url.protocol !== "https:" || url.username || url.password || url.port || !own) continue;
      const dimensions = url.pathname.match(/=w(\d+)-h(\d+)(?=-|$)/);
      const size = candidate?.sizes?.match?.(/(\d+)x(\d+)/);
      const width = Number(candidate?.width || size?.[1] || dimensions?.[1] || 0);
      const height = Number(candidate?.height || size?.[2] || dimensions?.[2] || 0);
      // Google image URLs expose a size suffix. Request the provider's larger
      // rendition and keep the crop and format options supplied by the service.
      if (!url.search && dimensions && /(^|\.)(googleusercontent\.com|ggpht\.com)$/.test(url.hostname)
        && Number(dimensions[1]) === Number(dimensions[2]) && Number(dimensions[1]) < 768) {
        url.pathname = url.pathname.replace(dimensions[0], "=w768-h768");
      }
      if (width * height > pixels) {
        best = url.href;
        pixels = width * height;
      }
    } catch {}
  }
  return best;
}
