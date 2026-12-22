// Un clic sur le bouton lit l'article de l'onglet affiché et l'envoie au dashboard, sur ce PC.
// Rien n'est lu sans clic, rien ne part ailleurs que sur 127.0.0.1.
globalThis.browser ??= chrome; // Chrome, Edge, Brave…
const DASH = "http://127.0.0.1:47615/wish";
const QUEUE_MAX = 30;

// S'exécute dans la page : seulement ce qui décrit l'article, pas le reste de la page.
async function grabPage() {
  const box = e => e.getBoundingClientRect();
  const seen = e => { const r = box(e); return r.width > 0 && r.height > 0; };
  const useful = e => e.matches("script, link, [itemprop]") || /^(og:|twitter:|product:|price|image$)/i.test(e.getAttribute("property") || e.getAttribute("name") || "");
  const head = [...document.querySelectorAll('meta[property], meta[name], meta[itemprop], script[type="application/ld+json"], link[rel="image_src"], [itemprop="price"][content]')]
    .filter(useful).map(e => (e.matches("script, meta, link") ? e.outerHTML : `<meta itemprop="price" content="${e.getAttribute("content").replace(/["<>&]/g, "")}">`)).join("\n");

  // grandes photos du haut de la page
  const big = [...document.images].filter(seen).map(i => ({ url: i.currentSrc || i.src, w: box(i).width, area: box(i).width * box(i).height, y: box(i).top + scrollY }))
    .filter(x => /^https?:/.test(x.url) && x.w >= 220 && x.y < innerHeight * 2.5);
  const max = Math.max(0, ...big.map(x => x.area));
  const images = [...new Set(big.filter(x => x.area >= max * 0.4).map(x => x.url))].slice(0, 8);

  const money = /(?:€|£|\$)\s?\d[\d\s.,]*|\d[\d\s.,]*(?:€|£|\$|EUR)/;
  const price = [...document.querySelectorAll('[data-testid*="price" i], [class*="price" i], [class*="prix" i], [id*="price" i]')]
    .filter(seen).map(e => (e.innerText || "").replace(/\n/g, "")).find(t => t.length < 80 && money.test(t))?.match(money)[0] || "";

  // le contenu des photos, quand le site laisse la page les relire (sinon le dashboard les télécharge)
  const pics = {};
  await Promise.all(images.slice(0, 6).map(async url => {
    try {
      const blob = await (await fetch(url, { credentials: "omit", signal: AbortSignal.timeout(8000) })).blob();
      if (!blob.type.startsWith("image/") || blob.size > 4e6) return;
      pics[url] = await new Promise((ok, ko) => { const r = new FileReader(); r.onload = () => ok(r.result.split(",")[1]); r.onerror = ko; r.readAsDataURL(blob); });
    } catch {}
  }));
  return { url: location.href, pageTitle: document.title, h1: (document.querySelector("h1")?.innerText || "").trim().slice(0, 200), head, price, images, pics };
}

async function post(item) {
  const r = await fetch(DASH, { method: "POST", headers: { "Content-Type": "application/json", "X-Dashboard": "1" }, body: JSON.stringify(item) });
  if (!r.ok) throw new Error("refus " + r.status);
}

// Dashboard fermé : l'article attend ici et part tout seul quand il rouvre
let flushing = null;
const readQueue = async () => (await browser.storage.local.get({ queue: [] })).queue;
async function flush() {
  flushing ||= (async () => {
    for (let q = await readQueue(); q.length; q = await readQueue()) {
      await post(q[0]);
      await browser.storage.local.set({ queue: (await readQueue()).slice(1) });
    }
  })().finally(() => (flushing = null));
  return flushing;
}

function say(tabId, text, color, title) {
  browser.action.setBadgeBackgroundColor({ tabId, color });
  browser.action.setBadgeText({ tabId, text });
  browser.action.setTitle({ tabId, title });
}

browser.action.onClicked.addListener(async tab => {
  // certains navigateurs ne donnent pas toujours l'onglet avec le clic
  tab ||= (await browser.tabs.query({ active: true, currentWindow: true }))[0] || (await browser.tabs.query({ active: true }))[0];
  if (!tab) return;
  if (!/^https?:/.test(tab.url || "")) return say(tab.id, "!", "#be3455", "Ouvre d'abord la page d'un article");
  say(tab.id, "…", "#646b80", "Lecture de l'article…");
  let item;
  try { [{ result: item }] = await browser.scripting.executeScript({ target: { tabId: tab.id }, func: grabPage }); } catch (e) { console.error(e); }
  if (!item) return say(tab.id, "!", "#be3455", "Impossible de lire cette page");
  await browser.storage.local.set({ queue: [...await readQueue(), item].slice(-QUEUE_MAX) });
  try {
    await flush();
    say(tab.id, "✓", "#15803d", "Ajouté à tes envies");
  } catch (e) {
    console.warn(e);
    browser.alarms.create("retry", { periodInMinutes: 1 });
    say(tab.id, "⏳", "#b45309", "Dashboard fermé : l'article sera envoyé quand tu l'ouvriras");
  }
});

browser.alarms.onAlarm.addListener(() => flush().then(() => browser.alarms.clear("retry")).catch(() => {}));
readQueue().then(q => { if (q.length) browser.alarms.create("retry", { delayInMinutes: 0.2, periodInMinutes: 1 }); });
