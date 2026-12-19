// Generated sample artwork for the preview harness: SVG gradients and shapes, no game art.

const svg = (w: number, h: number, body: string) =>
  `data:image/svg+xml;charset=utf-8,${encodeURIComponent(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">${body}</svg>`,
  )}`;

/** A very bright hero: near-white sky, sun, pale hills. The worst case for legibility. */
export const brightHero = svg(
  1920,
  620,
  `<defs>
    <linearGradient id="s" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#ffffff"/><stop offset="0.55" stop-color="#fff3c4"/><stop offset="1" stop-color="#ffd36e"/>
    </linearGradient>
    <radialGradient id="sun" cx="0.72" cy="0.32" r="0.35">
      <stop offset="0" stop-color="#ffffff"/><stop offset="0.4" stop-color="#fffbe6"/><stop offset="1" stop-color="#fffbe6" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="1920" height="620" fill="url(#s)"/>
  <rect width="1920" height="620" fill="url(#sun)"/>
  <path d="M0 470 Q 300 360 620 440 T 1240 420 T 1920 400 V620 H0Z" fill="#ffe7a3"/>
  <path d="M0 540 Q 420 450 860 520 T 1920 500 V620 H0Z" fill="#fff6d8"/>
  <g fill="#ffffff" opacity="0.9"><ellipse cx="380" cy="150" rx="150" ry="38"/><ellipse cx="470" cy="128" rx="90" ry="40"/><ellipse cx="1500" cy="210" rx="190" ry="34"/></g>`,
);

/** A very dark hero: night sky with a few stars and a deep violet horizon. */
export const darkHero = svg(
  1920,
  620,
  `<defs>
    <linearGradient id="n" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#03030a"/><stop offset="0.7" stop-color="#0e0b2a"/><stop offset="1" stop-color="#2a1458"/>
    </linearGradient>
    <radialGradient id="m" cx="0.8" cy="0.25" r="0.18">
      <stop offset="0" stop-color="#b7b2ff" stop-opacity="0.7"/><stop offset="1" stop-color="#b7b2ff" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <rect width="1920" height="620" fill="url(#n)"/>
  <rect width="1920" height="620" fill="url(#m)"/>
  <circle cx="1536" cy="155" r="34" fill="#dcd8ff"/>
  <g fill="#ffffff">${Array.from({ length: 70 }, (_, i) => {
    const x = (i * 337) % 1920;
    const y = (i * 151) % 420;
    return `<circle cx="${x}" cy="${y}" r="${(i % 3) * 0.6 + 0.6}" opacity="${0.35 + (i % 5) * 0.12}"/>`;
  }).join("")}</g>
  <path d="M0 520 L 180 470 L 320 500 L 520 430 L 700 490 L 940 450 L 1180 505 L 1400 460 L 1640 500 L 1920 470 V620 H0Z" fill="#07061a"/>
  <g fill="#ffcf6b">${Array.from({ length: 14 }, (_, i) => `<rect x="${200 + i * 112}" y="${545 + (i % 3) * 9}" width="5" height="7" opacity="0.8"/>`).join("")}</g>`,
);

/** A wordmark logo for the bright game. */
export const brightLogo = svg(
  860,
  200,
  `<g font-family="Segoe UI Variable Display, Segoe UI, sans-serif" font-weight="900" font-style="italic">
    <text x="12" y="140" font-size="132" fill="#2b1600" opacity="0.35" transform="translate(5 6)">EMBER RUN</text>
    <text x="12" y="140" font-size="132" fill="#ffffff" stroke="#7a3500" stroke-width="5" paint-order="stroke">EMBER RUN</text>
  </g>`,
);

/** Portrait cover art (600x900) for the bright game: sun over dunes, a runner's silhouette. */
export const brightCover = svg(
  600,
  900,
  `<defs>
    <linearGradient id="c" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#ff7a18"/><stop offset="0.55" stop-color="#ffb547"/><stop offset="1" stop-color="#7a2e00"/>
    </linearGradient>
  </defs>
  <rect width="600" height="900" fill="url(#c)"/>
  <circle cx="300" cy="360" r="150" fill="#fff4c9" opacity="0.9"/>
  <path d="M0 640 Q 160 560 300 620 T 600 600 V900 H0Z" fill="#5a1f00"/>
  <path d="M290 520 l18 0 l10 40 l22 30 l-12 6 l-22 -26 l-14 40 l-14 -4 l10 -48 z" fill="#2b0d00"/>`,
);

/** Portrait cover art for the dark game: a lighthouse beam over night water. */
export const darkCover = svg(
  600,
  900,
  `<defs>
    <linearGradient id="d" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#05041a"/><stop offset="0.6" stop-color="#1b1450"/><stop offset="1" stop-color="#3a1f78"/>
    </linearGradient>
  </defs>
  <rect width="600" height="900" fill="url(#d)"/>
  <path d="M330 300 L600 180 L600 300 Z" fill="#ffe9a8" opacity="0.35"/>
  <rect x="300" y="300" width="40" height="300" fill="#e8e4ff"/>
  <rect x="300" y="380" width="40" height="30" fill="#c0392b"/>
  <circle cx="320" cy="300" r="22" fill="#ffd36e"/>
  <path d="M0 640 H600 V900 H0Z" fill="#0a0826"/>`,
);

const palettes = [
  ["#ff9f43", "#ee5253", "#341f97"],
  ["#48dbfb", "#0abde3", "#222f3e"],
  ["#feca57", "#ff6b6b", "#5f27cd"],
  ["#1dd1a1", "#10ac84", "#0b3d2e"],
  ["#c8d6e5", "#8395a7", "#222f3e"],
  ["#ff9ff3", "#f368e0", "#341f97"],
  ["#54a0ff", "#2e86de", "#0c2461"],
  ["#ffd32a", "#ff793f", "#40407a"],
];

/** A 16:9 thumbnail: a gradient scene with a horizon and a few shapes, varied by `n`. */
export function thumbnail(n: number): string {
  const [a, b, c] = palettes[n % palettes.length];
  const sunX = 200 + ((n * 97) % 880);
  return svg(
    1280,
    720,
    `<defs>
      <linearGradient id="g" x1="0" y1="0" x2="0.4" y2="1"><stop offset="0" stop-color="${a}"/><stop offset="0.6" stop-color="${b}"/><stop offset="1" stop-color="${c}"/></linearGradient>
    </defs>
    <rect width="1280" height="720" fill="url(#g)"/>
    <circle cx="${sunX}" cy="${210 + (n % 3) * 40}" r="${70 + (n % 4) * 18}" fill="#ffffff" opacity="0.55"/>
    <path d="M0 ${480 + (n % 4) * 20} Q 320 ${380 + (n % 5) * 22} 640 460 T 1280 ${430 + (n % 3) * 30} V720 H0Z" fill="${c}" opacity="0.85"/>
    <path d="M0 620 Q 420 540 820 600 T 1280 580 V720 H0Z" fill="#000" opacity="0.35"/>
    <rect x="${120 + ((n * 211) % 900)}" y="${520 - (n % 4) * 30}" width="46" height="${90 + (n % 3) * 30}" rx="6" fill="#000" opacity="0.5"/>`,
  );
}

/** A synthetic in-game screenshot of any size: a scene (as `thumbnail`) with a small HUD. */
export function screenshotArt(n: number, w: number, h: number): string {
  const [a, b, c] = palettes[(n + 3) % palettes.length];
  const s = h / 720;
  return svg(
    w,
    h,
    `<defs>
      <linearGradient id="g" x1="0" y1="0" x2="0.3" y2="1"><stop offset="0" stop-color="${a}"/><stop offset="0.55" stop-color="${b}"/><stop offset="1" stop-color="${c}"/></linearGradient>
    </defs>
    <rect width="${w}" height="${h}" fill="url(#g)"/>
    <circle cx="${w * (0.25 + ((n * 37) % 50) / 100)}" cy="${h * 0.3}" r="${90 * s}" fill="#fff" opacity="0.5"/>
    <path d="M0 ${h * 0.68} Q ${w * 0.3} ${h * 0.52} ${w * 0.55} ${h * 0.64} T ${w} ${h * 0.6} V${h} H0Z" fill="${c}" opacity="0.9"/>
    <path d="M0 ${h * 0.86} Q ${w * 0.4} ${h * 0.76} ${w * 0.7} ${h * 0.84} T ${w} ${h * 0.8} V${h} H0Z" fill="#000" opacity="0.35"/>
    <rect x="${24 * s}" y="${24 * s}" width="${220 * s}" height="${18 * s}" rx="${9 * s}" fill="#000" opacity="0.45"/>
    <rect x="${28 * s}" y="${28 * s}" width="${150 * s}" height="${10 * s}" rx="${5 * s}" fill="#ff5d5d"/>
    <circle cx="${w - 90 * s}" cy="${90 * s}" r="${56 * s}" fill="#000" opacity="0.35" stroke="#fff" stroke-opacity="0.5" stroke-width="${3 * s}"/>
    <text x="${w - 24 * s}" y="${h - 24 * s}" text-anchor="end" font-family="Segoe UI, sans-serif" font-size="${22 * s}" fill="#fff" opacity="0.8">${w}×${h}</text>`,
  );
}
