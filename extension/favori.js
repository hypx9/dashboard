// Page servie par l'appli sur 127.0.0.1 : /favori donne le bouton à glisser, /ajout montre l'article avant de l'ajouter.
const $ = id => document.getElementById(id);

// Le favori : s'exécute dans la page de l'article, au clic seulement, puis ouvre /ajout avec ce qu'il a lu
function envie(dash) {
  const all = s => [...document.querySelectorAll(s)], box = e => e.getBoundingClientRect();
  const seen = e => { const r = box(e); return r.width > 0 && r.height > 0; };
  const quote = s => String(s || "").replace(/[&"<>]/g, c => "&#" + c.charCodeAt(0) + ";");
  let room = 200000;
  const head = [
    ...all("meta[property], meta[name], meta[itemprop]").filter(e => /^(og:|twitter:|product:|price|image$)/i.test(e.getAttribute("property") || e.getAttribute("name") || e.getAttribute("itemprop"))).map(e => e.outerHTML),
    ...all('[itemprop="price"][content]:not(meta)').map(e => '<meta itemprop="price" content="' + quote(e.getAttribute("content")) + '">'),
    ...all('script[type="application/ld+json"]').filter(e => /product/i.test(e.textContent)).map(e => e.outerHTML),
  ].filter(h => (room -= h.length) > 0 || (room += h.length, false)).join("\n");
  const big = [...document.images].filter(seen).map(i => ({ url: i.currentSrc || i.src, w: box(i).width, area: box(i).width * box(i).height, y: box(i).top + scrollY }))
    .filter(x => /^https?:/.test(x.url) && x.w >= 220 && x.y < innerHeight * 2.5);
  const max = Math.max(0, ...big.map(x => x.area));
  const images = [...new Set(big.filter(x => x.area >= max * 0.4).map(x => x.url))].slice(0, 8);
  const money = /(?:€|£|\$)\s?\d[\d\s.,]*|\d[\d\s.,]*(?:€|£|\$|EUR)/;
  const price = (all('[data-testid*="price" i], [class*="price" i], [class*="prix" i], [id*="price" i]')
    .filter(seen).map(e => (e.innerText || "").replace(/\n/g, "")).find(t => t.length < 80 && money.test(t)) || "").match(money);
  const h1 = document.querySelector("#productTitle") || all("h1").find(seen);
  const to = dash + "/ajout#" + encodeURIComponent(JSON.stringify({ url: location.href, pageTitle: document.title, h1: (h1 ? h1.innerText : "").trim().slice(0, 200), head, price: price ? price[0] : "", images }));
  if (!window.open(to, "_blank", "width=460,height=420")) location.href = to;
}

if (location.pathname === "/favori") {
  $("pose").hidden = false;
  $("fav").href = "javascript:" + encodeURIComponent(`(${envie})(${JSON.stringify(location.origin)})`);
  $("fav").onclick = e => { e.preventDefault(); $("aide").textContent = "Pas ici : glisse-le d'abord dans ta barre de favoris, puis clique dessus sur la page d'un article."; };
} else {
  $("ajout").hidden = false;
  let item = null;
  try { item = JSON.parse(decodeURIComponent(location.hash.slice(1))); } catch {}
  const web = u => { try { return /^https?:$/.test(new URL(u).protocol); } catch { return false; } };
  if (!item || !web(item.url)) {
    $("nom").textContent = "Article illisible"; $("info").textContent = "Colle plutôt son lien dans l'onglet Envies."; $("ok").hidden = true;
  } else {
    // seulement du texte : la page de l'article ne peut rien faire exécuter ici
    $("nom").textContent = item.h1 || item.pageTitle || item.url;
    $("info").textContent = [new URL(item.url).hostname.replace(/^www\./, ""), item.price].filter(Boolean).join(" · ");
    const photo = [item.images].flat().find(web);
    if (photo) { $("photo").onload = () => ($("photo").hidden = false); $("photo").src = photo; }
    // un court délai : pas d'ajout par un clic qui visait la page d'avant
    setTimeout(() => ($("ok").disabled = false), 500);
    $("ok").onclick = async () => {
      $("ok").disabled = true;
      try {
        const r = await fetch("/wish", { method: "POST", headers: { "Content-Type": "application/json", "X-Dashboard": "1" }, body: JSON.stringify(item) });
        if (!r.ok) throw new Error(r.status);
        $("ok").textContent = "Ajouté ✓";
        setTimeout(() => { window.close(); history.back(); }, 900);
      } catch { $("ok").disabled = false; $("info").textContent = "Raté : vérifie que le dashboard est ouvert, puis réessaie."; }
    };
  }
}
