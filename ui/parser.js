// Comprend du texte "parlé" en français et le transforme en tâches.
// ex : "demain faut que j'appelle le garage et vendredi rendre le dossier urgent"
(function (root) {
  const W = "[\\wÀ-ÿ'’]";
  const S = `(?<!${W})`;          // début de mot (marche avec les accents)
  const E = `(?!${W})`;           // fin de mot
  const R = (src, flags = "i") => new RegExp(src.replace(/\\b<|>\\b/g, m => (m === "\\b<" ? S : E)), flags);
  const AP = "['’]\\s?";          // apostrophe
  const PREP = `(?:(?:pour|d${AP}ici|avant|d[èe]s|ce|cette|le)\\s+)?`;
  const MOMENT = `(?:\\s+(?:matin|midi|soir|aprem|apr[eè]s[- ]midi))?`;

  const DAYS = { dimanche: 0, lundi: 1, mardi: 2, mercredi: 3, jeudi: 4, vendredi: 5, samedi: 6 };
  const DAY_RE = "(lundi|mardi|mercredi|jeudi|vendredi|samedi|dimanche)";
  const MONTHS = { janvier: 1, fevrier: 2, mars: 3, avril: 4, mai: 5, juin: 6, juillet: 7, aout: 8, septembre: 9, octobre: 10, novembre: 11, decembre: 12 };
  const NUM = { un: 1, une: 1, deux: 2, trois: 3, quatre: 4, cinq: 5, six: 6, sept: 7, huit: 8, neuf: 9, dix: 10, quinze: 15 };
  const deaccent = s => s.normalize("NFD").replace(/[̀-ͯ]/g, "");

  const fmt = d => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
  const day0 = d => new Date(d.getFullYear(), d.getMonth(), d.getDate());
  const addDays = (d, n) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
  const nextWeekday = (b, wd, includeToday = false) => {
    let diff = (wd - b.getDay() + 7) % 7;
    if (diff === 0 && !includeToday) diff = 7;
    return addDays(b, diff);
  };
  const dateFrom = (b, d, m, y) => {
    let year = y ? (+y < 100 ? 2000 + +y : +y) : b.getFullYear();
    let r = new Date(year, m - 1, d);
    if (!y && r < b) r = new Date(year + 1, m - 1, d);
    return r;
  };

  // ---------- Récurrence ----------
  const RECUR_RULES = [
    [R(`\\b<(?:tous\\s+les\\s+(?:jours|matins|soirs)|chaque\\s+(?:jour|matin|soir)|quotidiennement|au\\s+quotidien)>\\b`),
      (b) => ({ recur: { type: "daily" }, due: b })],
    [R(`\\b<(?:tous\\s+les|chaque)\\s+${DAY_RE}s?(?:\\s+(?:matin|midi|soir))?>\\b`),
      (b, m) => { const wd = DAYS[m[1].toLowerCase()]; return { recur: { type: "weekly", day: wd }, due: nextWeekday(b, wd, true) }; }],
    [R(`\\b<(?:toutes\\s+les\\s+semaines|chaque\\s+semaine|une\\s+fois\\s+par\\s+semaine)>\\b`),
      (b) => ({ recur: { type: "weekly", day: b.getDay() }, due: b })],
    [R(`\\b<(?:tous\\s+les\\s+mois|chaque\\s+mois|une\\s+fois\\s+par\\s+mois)>\\b`),
      (b) => ({ recur: { type: "monthly", day: b.getDate() }, due: b })],
  ];

  // ---------- Dates ----------
  const DATE_RULES = [
    [R(`\\b<${PREP}apr[eè]s[- ]demain${MOMENT}>\\b`), b => addDays(b, 2)],
    [R(`\\b<(?:depuis\\s+)?(?:hier|avant[- ]hier)${MOMENT}>\\b`), (b, m) => addDays(b, /avant/i.test(m[0]) ? -2 : -1)],
    [R(`\\b<${PREP}demain${MOMENT}>\\b`), b => addDays(b, 1)],
    [R(`\\b<${PREP}(?:aujourd${AP}hui|auj|ce\\s+matin|ce\\s+midi|ce\\s+soir|cette\\s+nuit|cet\\s+aprem|cet\\s+apr[eè]s[- ]midi|tout\\s+[àa]\\s+l${AP}heure|tant[ôo]t|tout\\s+de\\s+suite|maintenant|asap|au\\s+plus\\s+vite)>\\b`), b => b],
    [R(`\\b<${PREP}(?:la\\s+)?semaine\\s+pro(?:chaine)?>\\b`), b => nextWeekday(b, 1)],
    [R(`\\b<${PREP}(?:la\\s+)?fin\\s+de\\s+(?:la\\s+)?semaine>\\b`), b => nextWeekday(b, 5, true)],
    [R(`\\b<${PREP}(?:la\\s+)?fin\\s+du\\s+mois>\\b`), b => new Date(b.getFullYear(), b.getMonth() + 1, 0)],
    [R(`\\b<${PREP}(?:le\\s+|ce\\s+)?(?:week[- ]?end|weekend)>\\b`), b => (b.getDay() === 6 || b.getDay() === 0 ? b : nextWeekday(b, 6))],
    [R(`\\b<${PREP}dans\\s+(\\d+|un|une|deux|trois|quatre|cinq|six|sept|huit|neuf|dix|quinze)\\s+(jours?|semaines?|mois)>\\b`), (b, m) => {
      const n = NUM[m[1].toLowerCase()] || +m[1];
      const u = m[2].toLowerCase();
      if (u.startsWith("jour")) return addDays(b, n);
      if (u.startsWith("semaine")) return addDays(b, 7 * n);
      return new Date(b.getFullYear(), b.getMonth() + n, b.getDate());
    }],
    [R(`\\b<${PREP}${DAY_RE}(?:\\s+pro(?:chain)?)?${MOMENT}>\\b`), (b, m) => nextWeekday(b, DAYS[m[1].toLowerCase()])],
    [R(`\\b<${PREP}(?:le\\s+)?(\\d{1,2}|1er)\\s+(janvier|f[ée]vrier|mars|avril|mai|juin|juillet|ao[uû]t|septembre|octobre|novembre|d[ée]cembre)(?:\\s+(\\d{4}))?>\\b`),
      (b, m) => dateFrom(b, parseInt(m[1]), MONTHS[deaccent(m[2].toLowerCase())], m[3])],
    [R(`\\b<${PREP}(?:le\\s+)?(\\d{1,2})\\s*[\\/.-]\\s*(\\d{1,2})(?:\\s*[\\/.-]\\s*(\\d{2,4}))?>\\b`), (b, m) => dateFrom(b, +m[1], +m[2], m[3])],
    [R(`\\b<(?:pour\\s+|d${AP}ici\\s+|avant\\s+)?le\\s+(\\d{1,2}|1er)>\\b(?!\\s*h)`), (b, m) => {
      const d = parseInt(m[1]);
      let r = new Date(b.getFullYear(), b.getMonth(), d);
      if (r < b) r = new Date(b.getFullYear(), b.getMonth() + 1, d);
      return r;
    }],
  ];

  // ---------- Heure ----------
  const TIME_RULES = [
    [R(`\\b<(?:(?:vers|[àa]|avant|pour|d[èe]s)\\s+)?(\\d{1,2})\\s*h\\s*(\\d{2})?>\\b(?!\\s*(?:de|d${AP}))`), m => `${m[1].padStart(2, "0")}:${m[2] || "00"}`],
    [R(`\\b<(?:vers|[àa])\\s+midi>\\b`), () => "12:00"],
    [R(`\\b<(?:vers|[àa])\\s+minuit>\\b`), () => "23:59"],
  ];

  // ---------- Durée estimée (en minutes) ----------
  // "pendant 1h30", "en 2h", "20 min", "(45 min)", "une demi-heure", "un quart d'heure"
  const DUR_PRE = "(?:(?:pendant|durant|en|environ|~)\\s*)";
  const HNUM = { une: 1, un: 1, deux: 2, trois: 3, quatre: 4, cinq: 5 };
  const DUR_RULES = [
    [R(`\\(?\\b<${DUR_PRE}?(?:une\\s+)?demi[- ]heure>\\b\\)?`), () => 30],
    [R(`\\(?\\b<${DUR_PRE}?un\\s+quart\\s+d${AP}heure>\\b\\)?`), () => 15],
    [R(`\\(?\\b<${DUR_PRE}(une|un|deux|trois|quatre|cinq|\\d+)\\s*(?:h|heures?)(?:\\s*(\\d{1,2}))?(?:\\s*min)?>\\b\\)?`), m => (HNUM[m[1].toLowerCase()] || +m[1]) * 60 + (+m[2] || 0)],
    [R(`\\(\\s*(\\d+)\\s*h\\s*(\\d{1,2})?\\s*\\)`), m => +m[1] * 60 + (+m[2] || 0)],
    [R(`(?<!dans\\s+)\\(?\\b<${DUR_PRE}?(\\d+)\\s*(?:min|mins|minutes?|mn)>\\b\\)?`), m => +m[1]],
  ];

  // ---------- Priorité ----------
  const HIGH = R(`(?:\\b<(?:c${AP}est\\s+)?(?:tr[eè]s\\s+)?(?:urgent|urgence|important|imp[ée]ratif|critique|prioritaire|absolument|sans\\s+faute|grave)>\\b|!{2,})`, "gi");
  const LOW = R(`\\b<(?:si\\s+j${AP}ai\\s+le\\s+temps|quand\\s+j${AP}ai\\s+le\\s+temps|un\\s+de\\s+ces\\s+jours|un\\s+jour|[ée]ventuellement|pas\\s+press[ée]|rien\\s+de\\s+press[ée]|quand\\s+je\\s+peux|[àa]\\s+l${AP}occasion|si\\s+possible|optionnel)>\\b`, "gi");
  const ASAP = R(`\\b<(?:asap|au\\s+plus\\s+vite|tout\\s+de\\s+suite|maintenant)>\\b`);

  // ---------- Formules à virer ----------
  const FILLERS = [
    R(`^(?:et|alors|bon|euh+|donc|aussi|puis|ensuite|apr[eè]s|sinon|ah|oh|ok|et\\s+puis)>\\b\\s*,?\\s*`),
    R(`^(?:il\\s+)?(?:faut|faudrait|faudra)\\s+(?:absolument\\s+|vraiment\\s+|aussi\\s+|encore\\s+)?(?:que\\s+(?:je\\s+|j${AP}|tu\\s+|t${AP}))?`),
    R(`^(?:je\\s+dois|j${AP}dois|jdois|je\\s+devrais|je\\s+vais\\s+devoir|je\\s+dois\\s+absolument)>\\b\\s*`),
    R(`^(?:(?:ne\\s+)?pas\\s+oublier\\s+(?:de\\s+|d${AP})|n${AP}?oublie\\s+pas\\s+(?:de\\s+|d${AP})|faut\\s+pas\\s+que\\s+j${AP}oublie\\s+(?:de\\s+|d${AP})|penser\\s+[àa]\\s+|pense\\s+[àa]\\s+|rappelle[- ]?moi\\s+(?:de\\s+|d${AP})|j${AP}ai\\s+besoin\\s+(?:de\\s+|d${AP})|je\\s+veux\\s+|j${AP}aimerais\\s+|il\\s+me\\s+faut\\s+|j${AP}ai\\s+[àa]\\s+|je\\s+vais\\s+)`),
    R(`^j${AP}ai\\s+(?=(?:un\\s+|une\\s+|mon\\s+|ma\\s+)?(?:rdv|rendez|r[ée]union|cours|sport|exam|partiel|entretien|appel|call|meeting|m[ée]decin|dentiste))`),
    R(`^(?:que\\s+je\\s+|que\\s+j${AP}|qu${AP}il\\s+faut\\s+(?:que\\s+je\\s+)?)`),
    R(`^(?:je\\s+|j${AP})(?!ai>\\b)(?=[a-zà-ÿ]{3,}e(?:s|nt)?>\\b)`),
  ];

  // ---------- Catégories ----------
  const CATS = [
    { id: "sante",  emoji: "💊", label: "Santé",       kw: /m[ée]decin|docteur|dentiste|pharmacie|ordonnance|kin[ée]|vaccin|m[ée]dicament|h[ôo]pital|ophtalmo|psy|ost[ée]o|g[ée]n[ée]raliste|sant[ée]/i },
    { id: "admin",  emoji: "📄", label: "Papiers",     kw: /imp[ôo]ts?|papiers?|banque|factures?|payer|\bcaf\b|assurance|mutuelle|d[ée]clar|formulaire|loyer|virement|rembours|passeport|carte\s+d|pr[ée]fecture|abonnement|r[ée]silier|contrat|courrier|lettre|administrati|s[ée]cu|urssaf|pôle\s+emploi|france\s+travail/i },
    { id: "sport",  emoji: "🏋️", label: "Sport",       kw: /sport|salle|muscu|courir|course\s+[àa]\s+pied|running|footing|yoga|piscine|natation|v[ée]lo|foot|basket|entra[iî]nement|s[ée]ance/i },
    { id: "rdv",    emoji: "📅", label: "Rendez-vous", kw: /\brdv\b|rendez[- ]vous|entretien/i },
    { id: "appel",  emoji: "📞", label: "Appels",      kw: /appeler|t[ée]l[ée]phoner|rappeler|appelle|t[ée]l[ée]phone|joindre|\bsms\b|envoyer\s+un\s+message|r[ée]pondre\s+[àa]/i },
    { id: "taf",    emoji: "💼", label: "Boulot",      kw: /r[ée]union|meeting|projet|client|boss|patron|chef|\btaf\b|travail|boulot|rapport|pr[ée]sentation|deadline|rendu|rendre|dossier|\bmails?\b|e-?mails?|coll[èe]gue|\bcall\b|facturer|devis|slides?|stage/i },
    { id: "etudes", emoji: "📚", label: "Études",      kw: /cours(?!es)|r[ée]viser|r[ée]vision|exam|partiel|devoirs?|\btd\b|\btp\b|m[ée]moire|\bprof\b|\bfac\b|[ée]cole|lire\s+le\s+chapitre|exercices?|contr[ôo]le|\bbac\b/i },
    { id: "courses",emoji: "🛒", label: "Courses",     kw: /acheter|courses|supermarch|magasin|\bpain\b|\blait\b|commander|amazon|march[ée]|[ée]picerie|boulangerie|cadeau|r[ée]cup[ée]rer\s+(?:un|le|mon|ma)\s+colis|colis/i },
    { id: "maison", emoji: "🏠", label: "Maison",      kw: /m[ée]nage|lessive|linge|vaisselle|ranger|poubelles?|aspirateur|nettoyer|laver|cuisiner|faire\s+[àa]\s+manger|r[ée]parer|plantes?|arroser|bricol|repasser|chambre|frigo|lit\b/i },
  ];
  const DEFAULT_CAT = { id: "perso", emoji: "✨", label: "Perso" };
  const categorize = text => CATS.find(c => c.kw.test(text)) || DEFAULT_CAT;
  const catById = id => CATS.find(c => c.id === id) || DEFAULT_CAT;

  // ---------- Découpage en plusieurs tâches ----------
  const TASK_NOUNS = /^(?:rdv|rendez|r[ée]union|meeting|mail|appel|call|courses|sport|m[ée]nage|lessive|vaisselle|devoirs?|exam|partiel|entretien|cours|s[ée]ance)/i;
  const DATE_START = R(`^(?:demain|apr[eè]s[- ]demain|aujourd${AP}hui|ce\\s+(?:soir|matin|midi|week)|cet\\s+apr|lundi|mardi|mercredi|jeudi|vendredi|samedi|dimanche|le\\s+\\d|la\\s+semaine|dans\\s+\\S+\\s+(?:jours?|semaines?|mois)|tous\\s+les|chaque|vers\\s+\\d|[àa]\\s+\\d)`);

  function stripFillers(s) {
    let prev;
    s = s.trim();
    do { prev = s; for (const f of FILLERS) s = s.replace(f, "").trim(); } while (s !== prev);
    return s;
  }

  function looksLikeNewTask(frag) {
    const raw = frag.trim();
    if (!raw) return false;
    const stripped = stripFillers(raw);
    if (stripped.toLowerCase() !== raw.toLowerCase()) return true;    // "faut que", "je dois"…
    if (DATE_START.test(raw)) return true;
    const words = stripped.split(/\s+/);
    if (TASK_NOUNS.test(words[0])) return true;
    return words.length >= 2 && /^[a-zà-ÿ]{3,}(?:er|ir|re|oir|dre)$/i.test(words[0]);   // commence par un infinitif
  }

  function splitClauses(input) {
    const parts = input.replace(/\r/g, "").split(
      /(\n+|;|•|(?<!\d)[.!?]+(?!\d)|,|\s+et\s+(?:puis\s+|aussi\s+|apr[eè]s\s+|ensuite\s+)?|\s+puis\s+|\s+ensuite\s+|\s+apr[eè]s\s+[çc]a\s+|\s+sinon\s+|\s+aussi\s+(?=faut|il\s+faut|je\s+dois|j['’]))/i
    );
    const out = [];
    for (let i = 0; i < parts.length; i += 2) {
      const frag = (parts[i] || "").trim();
      const sep = parts[i - 1];
      if (!frag) continue;
      const hard = !sep || /[\n;•.!?]/.test(sep);
      if (out.length && !hard && !looksLikeNewTask(frag)) out[out.length - 1] += (sep.trim() === "," ? ", " : sep.replace(/\s+/g, " ")) + frag;
      else out.push(frag);
    }
    return out;
  }

  // "que je fasse le ménage" -> "faire le ménage"
  const IRREG = { fasse: "faire", fais: "faire", aille: "aller", vais: "aller", prenne: "prendre", prends: "prendre", rende: "rendre", rends: "rendre",
    appelle: "appeler", rappelle: "rappeler", jette: "jeter", "achète": "acheter", envoie: "envoyer", paie: "payer", paye: "payer", nettoie: "nettoyer",
    essaie: "essayer", "écrive": "écrire", "écris": "écrire", dise: "dire", lise: "lire", voie: "voir", finisse: "finir", "réfléchisse": "réfléchir",
    sorte: "sortir", parte: "partir", mette: "mettre", "mets": "mettre", fasses: "faire", puisse: "pouvoir", sois: "être", aie: "avoir",
    "règle": "régler", "répète": "répéter", "complète": "compléter", "lève": "lever", "amène": "amener", "ramène": "ramener", "emmène": "emmener" };
  function toInfinitive(text) {
    const m = text.match(/^(\S+)(.*)$/s);
    if (!m) return text;
    const w = m[1].toLowerCase();
    let inf = IRREG[w];
    if (!inf && /[a-zà-ÿ]{3,}e$/i.test(w)) inf = w + "r";
    return inf ? inf + m[2] : text;
  }

  // ---------- Une phrase -> une tâche ----------
  function parseOne(clause, now = new Date()) {
    const base = day0(now);
    let s = " " + clause.trim() + " ";
    let due = null, time = null, recur = null, prio = "normale", dur = null;

    const take = (re, fn) => {
      const m = s.match(re);
      if (!m) return false;
      s = s.slice(0, m.index) + " " + s.slice(m.index + m[0].length);
      fn(m);
      return true;
    };

    for (const [re, fn] of RECUR_RULES) if (take(re, m => { const r = fn(base, m); recur = r.recur; due = r.due; })) break;
    if (ASAP.test(s)) prio = "haute";
    for (const [re, fn] of DATE_RULES) if (take(re, m => { if (!due) due = fn(base, m); })) break;
    for (const [re, fn] of DUR_RULES) if (take(re, m => { dur = fn(m) || null; })) break;
    for (const [re, fn] of TIME_RULES) if (take(re, m => { time = fn(m); })) break;
    { const b4 = s; s = s.replace(HIGH, " "); if (s !== b4) prio = "haute"; }
    { const b4 = s; s = s.replace(LOW, " "); if (s !== b4) prio = "basse"; }
    if (time && !due) due = base;

    let text = stripFillers(s.replace(/\s+/g, " "));
    if (R(`(?:^|\\s)(?:je\\s|j${AP})`).test(clause)) text = toInfinitive(text);
    text = text
      .replace(R(`^(?:de\\s+|d${AP}|[àa]\\s+|que\\s+|qu${AP}|et\\s+)`), "")
      .replace(R(`\\s+(?:pour|le|la|avant|[àa]|de|d${AP}ici|et|c${AP}est|vers|ce|cette)\\s*$`), "")
      .replace(/^[\s,.:;!?-]+|[\s,.:;!?-]+$/g, "")
      .replace(/\s+([,])/g, "$1")
      .trim();
    if (!text) return null;
    text = text.charAt(0).toUpperCase() + text.slice(1);

    return { text, due: due ? fmt(due) : null, time, prio, recur, dur, cat: categorize(text).id };
  }

  function parse(input, now = new Date()) {
    return splitClauses(input).map(c => parseOne(c, now)).filter(Boolean);
  }

  // Juste une date ("lundi", "dans 3 jours", "15/01"…) pour reprogrammer
  function parseDate(input, now = new Date()) {
    const r = parseOne(input + " x", now);
    return r ? { due: r.due, time: r.time, recur: r.recur } : { due: null, time: null, recur: null };
  }

  function nextOccurrence(task, now = new Date()) {
    const base = day0(now);
    const r = task.recur;
    if (!r) return null;
    if (r.type === "daily") return fmt(addDays(base, 1));
    if (r.type === "weekly") return fmt(nextWeekday(base, r.day));
    if (r.type === "monthly") {
      let d = new Date(base.getFullYear(), base.getMonth(), r.day);
      if (d <= base) d = new Date(base.getFullYear(), base.getMonth() + 1, r.day);
      return fmt(d);
    }
    return null;
  }

  const api = { parse, parseOne, parseDate, categorize, catById, nextOccurrence, fmt, CATS, DEFAULT_CAT };
  if (typeof module !== "undefined") module.exports = api; else root.TaskParser = api;
})(this);
