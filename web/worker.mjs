const assets = new Map([
  ["/", "text/html; charset=utf-8"],
  ["/index.html", "text/html; charset=utf-8"],
  ["/ratipaint.js", "text/javascript; charset=utf-8"],
  ["/ratipaint_bg.wasm", "application/wasm"],
]);

export default {
  async fetch({ url, method }) {
    const { host, pathname, protocol, search } = new URL(url);
    const asset = pathname.replace(/^\/[a-f0-9]{16}(?=\/ratipaint(?:\.js|_bg\.wasm)$)/, "");
    const type = assets.get(asset);
    if (host !== "paint.rati.chat" || !type) return new Response(null, { status: 404 });
    if (method !== "GET" && method !== "HEAD") {
      return new Response(null, { status: 405, headers: { Allow: "GET, HEAD" } });
    }
    if (protocol !== "https:") {
      return Response.redirect(`https://paint.rati.chat${pathname}${search}`, 308);
    }

    const versioned = asset !== pathname;
    const origin = await fetch(`https://atimics.github.io/ratipaint${pathname}`, {
      method,
      redirect: "manual",
      cache: versioned ? undefined : "no-store",
    });
    if (origin.status !== 200) return new Response(null, { status: 502 });
    return new Response(origin.body, {
      headers: {
        "Content-Type": type,
        "X-Content-Type-Options": "nosniff",
        "Cache-Control": versioned ? "public, max-age=31536000, immutable" : "no-cache",
      },
    });
  },
};
