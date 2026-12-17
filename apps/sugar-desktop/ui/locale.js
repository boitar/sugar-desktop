let currentLocale = "zh-TW";
let twMap = Object.create(null);
let replaceRegex = null;

function escapeRegex(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function rebuildMatcher() {
  const keys = Object.keys(twMap)
    .filter((key) => key.length >= 2 && twMap[key] && twMap[key] !== key && !key.includes(" · "))
    .sort((a, b) => b.length - a.length);
  replaceRegex = keys.length ? new RegExp(keys.map(escapeRegex).join("|"), "g") : null;
}

export function setLocaleState(locale, labels) {
  if (locale === "zh-CN" || locale === "zh-TW") {
    currentLocale = locale;
  }
  if (labels && typeof labels === "object") {
    twMap = Object.create(null);
    for (const [key, value] of Object.entries(labels)) {
      if (typeof value !== "string" || !value) continue;
      twMap[key] = value;
      const trimmed = key.trim();
      if (trimmed && !twMap[trimmed]) twMap[trimmed] = value;
    }
    rebuildMatcher();
  }
}

export function getLocale() {
  return currentLocale;
}

export function isTw() {
  return currentLocale === "zh-TW";
}

function lookupExact(text) {
  if (Object.hasOwn(twMap, text)) return twMap[text];
  const trimmed = text.trim();
  if (trimmed && Object.hasOwn(twMap, trimmed)) return twMap[trimmed];
  return null;
}

export function tName(text) {
  if (!isTw() || typeof text !== "string" || !text) return text;
  const direct = lookupExact(text);
  if (direct) return direct;

  const qtyMatch = text.match(/^(.*?)(\s*[×xX]\s*\d+)$/);
  if (qtyMatch) {
    const head = tName(qtyMatch[1]);
    if (head !== qtyMatch[1]) return head + qtyMatch[2];
  }

  const colonMatch = text.match(/^([^：:]+[：:])(.+)$/);
  if (colonMatch) {
    const prefix = colonMatch[1];
    const body = colonMatch[2];
    const mappedPrefix = lookupExact(prefix.slice(0, -1));
    const mappedBody = tName(body);
    if (mappedPrefix || mappedBody !== body) {
      return (mappedPrefix ? mappedPrefix + "：" : prefix) + mappedBody;
    }
  }

  for (const sep of [" → ", " / ", " · ", "、", "／"]) {
    if (text.includes(sep)) {
      const parts = text.split(sep).map((part) => tName(part));
      return parts.join(sep);
    }
  }

  return text;
}

export function tText(text) {
  if (!isTw() || typeof text !== "string" || !text) return text;
  const direct = lookupExact(text);
  if (direct) return direct;
  let out = text.replace(/「([^」]+)」/g, (_, inner) => `「${tName(inner)}」`);
  out = out.replace(/【([^】]+)】/g, (_, inner) => `【${tName(inner)}】`);
  if (replaceRegex) {
    out = out.replace(replaceRegex, (match) => twMap[match] || match);
  }
  return out;
}
