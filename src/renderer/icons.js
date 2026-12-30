(function () {
  const paths = {
    servers: '<rect x="3" y="4" width="18" height="6" rx="2"/><rect x="3" y="14" width="18" height="6" rx="2"/><path d="M7 7h.01M7 17h.01M11 7h6M11 17h6"/>',
    terminal: '<rect x="3" y="4" width="18" height="16" rx="3"/><path d="m7 9 3 3-3 3M13 15h4"/>',
    layers: '<path d="m12 3 9 5-9 5-9-5 9-5Z"/><path d="m3 12 9 5 9-5M3 16l9 5 9-5"/>',
    sparkles: '<path d="m12 3 1.4 4.1L17.5 8.5l-4.1 1.4L12 14l-1.4-4.1-4.1-1.4 4.1-1.4L12 3ZM19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8L19 15ZM5 14l.7 1.8 1.8.7-1.8.7L5 19l-.7-1.8-1.8-.7 1.8-.7L5 14Z"/>',
    settings: '<path d="M4 6h10M18 6h2M4 12h2M10 12h10M4 18h6M14 18h6"/><circle cx="16" cy="6" r="2"/><circle cx="8" cy="12" r="2"/><circle cx="12" cy="18" r="2"/>',
    plus: '<path d="M12 5v14M5 12h14"/>',
    search: '<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>',
    refresh: '<path d="M20 11a8 8 0 0 0-14.9-3M4 4v4h4M4 13a8 8 0 0 0 14.9 3M20 20v-4h-4"/>',
    grid: '<rect x="3" y="3" width="7" height="7" rx="2"/><rect x="14" y="3" width="7" height="7" rx="2"/><rect x="3" y="14" width="7" height="7" rx="2"/><rect x="14" y="14" width="7" height="7" rx="2"/>',
    list: '<path d="M8 6h13M8 12h13M8 18h13"/><circle cx="4" cy="6" r="1"/><circle cx="4" cy="12" r="1"/><circle cx="4" cy="18" r="1"/>',
    edit: '<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L8 18l-4 1 1-4L16.5 3.5Z"/>',
    trash: '<path d="M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14M10 11v6M14 11v6"/>',
    pin: '<path d="m9 3 6 0 1 7 3 2v2H5v-2l3-2 1-7ZM12 14v7"/>',
    play: '<path d="m8 5 11 7-11 7V5Z"/>',
    x: '<path d="m6 6 12 12M18 6 6 18"/>',
    check: '<path d="m5 12 4 4L19 6"/>',
    warning: '<path d="M12 3 2.8 19h18.4L12 3Z"/><path d="M12 9v4M12 17h.01"/>',
    shield: '<path d="M12 3 4.5 6v5.3c0 4.5 3 8 7.5 9.7 4.5-1.7 7.5-5.2 7.5-9.7V6L12 3Z"/><path d="m9 12 2 2 4-4"/>',
    lock: '<rect x="4" y="10" width="16" height="11" rx="3"/><path d="M8 10V7a4 4 0 0 1 8 0v3M12 14v3"/>',
    unlock: '<rect x="4" y="10" width="16" height="11" rx="3"/><path d="M8 10V7a4 4 0 0 1 7.5-2M12 14v3"/>',
    palette: '<path d="M12 3a9 9 0 0 0 0 18h1.5a1.8 1.8 0 0 0 1.2-3.1c-.8-.8-.2-2.2.9-2.2H18a3 3 0 0 0 3-3A9.7 9.7 0 0 0 12 3Z"/><circle cx="7.5" cy="10" r=".7"/><circle cx="10" cy="6.8" r=".7"/><circle cx="15" cy="7" r=".7"/><circle cx="17.5" cy="11" r=".7"/>',
    info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 8h.01"/>',
    folder: '<path d="M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6Z"/>',
    upload: '<path d="M12 16V4M7 9l5-5 5 5M5 20h14"/>',
    download: '<path d="M12 4v12M7 11l5 5 5-5M5 20h14"/>',
    chevronDown: '<path d="m6 9 6 6 6-6"/>',
    chevronRight: '<path d="m9 6 6 6-6 6"/>',
    cpu: '<rect x="6" y="6" width="12" height="12" rx="2"/><rect x="9" y="9" width="6" height="6" rx="1"/><path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4"/>',
    memory: '<rect x="3" y="7" width="18" height="10" rx="2"/><path d="M7 10v4M11 10v4M15 10v4M6 17v3M10 17v3M14 17v3M18 17v3"/>',
    disk: '<ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v6c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6"/>',
    wifiOff: '<path d="m3 3 18 18M8.5 8.5A11.8 11.8 0 0 1 21 9M5 12a10 10 0 0 1 2.2-1.7M19 12a10 10 0 0 0-2.3-1.8M8.5 15.2a5.7 5.7 0 0 1 7 0M12 19h.01"/>',
    wifi: '<path d="M4.5 10.5a11 11 0 0 1 15 0M7.5 13.5a6.5 6.5 0 0 1 9 0M10.3 16.5a2.4 2.4 0 0 1 3.4 0M12 20h.01"/>',
    activity: '<path d="M3 12h4l2.2-7 4.1 14L15.5 12H21"/>',
    globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3.2 3 14.8 0 18M12 3c-3 3.2-3 14.8 0 18"/>',
    key: '<circle cx="8" cy="15" r="4"/><path d="m11 12 9-9M16 7l2 2M18.5 4.5 21 7"/>',
    clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
    code: '<path d="m8 8-4 4 4 4M16 8l4 4-4 4M14 5l-4 14"/>',
    book: '<path d="M4 5a2 2 0 0 1 2-2h13v16H6a2 2 0 0 0-2 2V5Z"/><path d="M4 19a2 2 0 0 1 2-2h13"/>',
    wrench: '<path d="M14.5 6.5a4 4 0 0 0-5 5L4 17l3 3 5.5-5.5a4 4 0 0 0 5-5l-2.5 2.5-3-3 2.5-2.5Z"/>',
    wand: '<path d="m4 20 11-11M14 4l1-2 1 2 2 1-2 1-1 2-1-2-2-1 2-1ZM19 11l.7-1.3L21 9l-1.3-.7L19 7l-.7 1.3L17 9l1.3.7L19 11ZM7 4l.8-1.5L9.5 2l-1.7-.5L7 0l-.8 1.5L4.5 2l1.7.5L7 4Z"/>',
    more: '<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>',
    minimize: '<path d="M5 12h14"/>',
    maximize: '<rect x="5" y="5" width="14" height="14" rx="2"/>',
    close: '<path d="m6 6 12 12M18 6 6 18"/>',
    database: '<ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v7c0 1.7 3.6 3 8 3s8-1.3 8-3V5M4 12v7c0 1.7 3.6 3 8 3s8-1.3 8-3v-7"/>',
    bolt: '<path d="M13 2 4 14h7l-1 8 9-12h-7l1-8Z"/>',
    filter: '<path d="M4 5h16l-6 8v5l-4 2v-7L4 5Z"/>',
    copy: '<rect x="8" y="8" width="11" height="11" rx="2"/><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>',
    file: '<path d="M6 3h8l4 4v14H6V3Z"/><path d="M14 3v5h5M9 13h6M9 17h6"/>',
    eye: '<path d="M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6Z"/><circle cx="12" cy="12" r="2.5"/>',
    eyeOff: '<path d="m3 3 18 18M10.6 6.2A10.6 10.6 0 0 1 12 6c6 0 9.5 6 9.5 6a16 16 0 0 1-2.4 3.3M6.4 7.3A16 16 0 0 0 2.5 12s3.5 6 9.5 6a9.8 9.8 0 0 0 3-.5M9.9 9.9a3 3 0 0 0 4.2 4.2"/>',
    arrowUpRight: '<path d="M7 17 17 7M8 7h9v9"/>',
    externalLink: '<path d="M14 4h6v6M20 4l-9 9"/><path d="M18 13v5a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h5"/>',
    desktop: '<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/>',
    arrowLeft: '<path d="M19 12H5M11 6l-6 6 6 6"/>',
    power: '<path d="M12 3v9M6.7 6.7a8 8 0 1 0 10.6 0"/>',
    sliders: '<path d="M5 6h14M5 12h14M5 18h14"/><circle cx="9" cy="6" r="2"/><circle cx="15" cy="12" r="2"/><circle cx="8" cy="18" r="2"/>',
    package: '<path d="m12 3 8 4.5v9L12 21l-8-4.5v-9L12 3Z"/><path d="m4.5 7.5 7.5 4 7.5-4M12 11.5V21"/>',
    docker: '<path d="M3 12h18v4a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4v-4Z"/><path d="M7 12V9h3v3M11 12V9h3v3M15 12V9h3v3M11 9V6h3v3"/><path d="M21 11c1 0 1.7.5 2 1.5"/>',
    stop: '<rect x="6" y="6" width="12" height="12" rx="2"/>',
    downloadCloud: '<path d="M7 18a5 5 0 0 1-.6-9.9A7 7 0 0 1 19.5 10 4 4 0 0 1 19 18H7Z"/><path d="M12 11v7M9 15l3 3 3-3"/>',
    bell: '<path d="M18 9a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9Z"/><path d="M10 21h4"/>',
    orbit: '<circle cx="12" cy="12" r="3"/><ellipse cx="12" cy="12" rx="10" ry="5" transform="rotate(-28 12 12)"/><circle cx="19.2" cy="7.3" r="1.5"/>'
  };

  function get(name, size = 18) {
    const content = paths[name] || paths.info;
    return `<svg class="icon" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${content}</svg>`;
  }

  function brand(size = 42) {
    return `<svg width="${size}" height="${size}" viewBox="0 0 48 48" fill="none" aria-hidden="true">
      <defs>
        <linearGradient id="orbitBrandGradient" x1="6" y1="5" x2="42" y2="43" gradientUnits="userSpaceOnUse">
          <stop stop-color="#2dd4bf"/>
          <stop offset=".58" stop-color="#38bdf8"/>
          <stop offset="1" stop-color="#fbbf24"/>
        </linearGradient>
      </defs>
      <rect x="2" y="2" width="44" height="44" rx="14" fill="url(#orbitBrandGradient)"/>
      <ellipse cx="24" cy="24" rx="17" ry="7.2" transform="rotate(-28 24 24)" stroke="white" stroke-opacity=".88" stroke-width="2"/>
      <circle cx="24" cy="24" r="6.4" fill="white"/>
      <circle cx="24" cy="24" r="2.8" fill="#0b1728"/>
      <circle cx="38.2" cy="13.8" r="2.6" fill="#fef3c7"/>
    </svg>`;
  }

  function empty(kind) {
    if (kind === "commands") {
      return `<svg class="empty-art" viewBox="0 0 220 160" fill="none" aria-hidden="true">
        <defs><linearGradient id="emptyCmdA" x1="44" y1="34" x2="176" y2="128" gradientUnits="userSpaceOnUse"><stop stop-color="#2dd4bf"/><stop offset="1" stop-color="#38bdf8"/></linearGradient></defs>
        <circle cx="110" cy="80" r="66" stroke="rgba(148,163,184,.16)" stroke-dasharray="4 7"/>
        <rect x="52" y="38" width="116" height="78" rx="16" fill="#0f2035" stroke="rgba(148,163,184,.24)"/>
        <path d="M72 59h28M72 74h44M72 89h64" stroke="rgba(226,232,240,.32)" stroke-width="5" stroke-linecap="round"/>
        <rect x="144" y="70" width="45" height="38" rx="12" fill="url(#emptyCmdA)"/>
        <path d="m156 82 6 6-6 6M166 94h10" stroke="#07111f" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>
        <circle cx="187" cy="44" r="5" fill="#fbbf24"/>
      </svg>`;
    }
    if (kind === "tasks") {
      return `<svg class="empty-art" viewBox="0 0 220 160" fill="none" aria-hidden="true">
        <defs><linearGradient id="emptyTaskA" x1="50" y1="34" x2="172" y2="132" gradientUnits="userSpaceOnUse"><stop stop-color="#fbbf24"/><stop offset="1" stop-color="#fb7185"/></linearGradient></defs>
        <circle cx="110" cy="82" r="67" stroke="rgba(148,163,184,.15)" stroke-dasharray="3 8"/>
        <rect x="58" y="36" width="104" height="30" rx="11" fill="#12243a" stroke="rgba(148,163,184,.22)"/>
        <rect x="58" y="75" width="104" height="30" rx="11" fill="#12243a" stroke="rgba(148,163,184,.22)"/>
        <rect x="58" y="114" width="104" height="20" rx="10" fill="#0e1d30" stroke="rgba(148,163,184,.16)"/>
        <circle cx="76" cy="51" r="5" fill="#2dd4bf"/><path d="m73.5 51 1.8 1.8 3.2-3.5" stroke="#07111f" stroke-width="1.4"/>
        <circle cx="76" cy="90" r="5" fill="url(#emptyTaskA)"/><path d="M89 51h46M89 90h38M89 124h54" stroke="rgba(226,232,240,.35)" stroke-width="5" stroke-linecap="round"/>
        <path d="M167 58c8 11 8 27 0 38" stroke="#38bdf8" stroke-width="2" stroke-dasharray="4 5" stroke-linecap="round"/>
      </svg>`;
    }
    if (kind === "ai") {
      return `<svg class="empty-art" viewBox="0 0 220 160" fill="none" aria-hidden="true">
        <defs><linearGradient id="emptyAiA" x1="58" y1="35" x2="164" y2="130" gradientUnits="userSpaceOnUse"><stop stop-color="#38bdf8"/><stop offset=".5" stop-color="#818cf8"/><stop offset="1" stop-color="#fbbf24"/></linearGradient></defs>
        <circle cx="110" cy="82" r="62" stroke="rgba(148,163,184,.16)" stroke-dasharray="5 8"/>
        <path d="m110 34 11 29 29 11-29 11-11 29-11-29-29-11 29-11 11-29Z" fill="url(#emptyAiA)"/>
        <path d="m110 58 6 16 16 6-16 6-6 16-6-16-16-6 16-6 6-16Z" fill="#0b1728" fill-opacity=".78"/>
        <circle cx="53" cy="48" r="4" fill="#2dd4bf"/><circle cx="168" cy="59" r="3" fill="#fbbf24"/><circle cx="158" cy="126" r="4" fill="#38bdf8"/>
      </svg>`;
    }
    return `<svg class="empty-art" viewBox="0 0 240 170" fill="none" aria-hidden="true">
      <defs>
        <linearGradient id="emptyServerA" x1="52" y1="32" x2="190" y2="140" gradientUnits="userSpaceOnUse">
          <stop stop-color="#2dd4bf"/>
          <stop offset=".55" stop-color="#38bdf8"/>
          <stop offset="1" stop-color="#818cf8"/>
        </linearGradient>
      </defs>
      <circle cx="120" cy="86" r="68" stroke="rgba(148,163,184,.16)" stroke-dasharray="5 8"/>
      <circle cx="120" cy="86" r="48" stroke="rgba(148,163,184,.12)"/>
      <rect x="82" y="49" width="76" height="33" rx="10" fill="#11233a" stroke="rgba(148,163,184,.25)"/>
      <rect x="82" y="89" width="76" height="33" rx="10" fill="#11233a" stroke="rgba(148,163,184,.25)"/>
      <path d="M98 65h.01M98 105h.01M111 65h29M111 105h29" stroke="url(#emptyServerA)" stroke-width="4" stroke-linecap="round"/>
      <circle cx="183" cy="50" r="11" fill="#0c1a2d" stroke="#2dd4bf" stroke-width="2"/>
      <path d="M183 44v12M177 50h12" stroke="#2dd4bf" stroke-width="2" stroke-linecap="round"/>
      <circle cx="57" cy="120" r="5" fill="#fbbf24"/>
      <path d="M42 62c9-17 25-25 43-28" stroke="#38bdf8" stroke-width="2" stroke-linecap="round" stroke-dasharray="3 6"/>
    </svg>`;
  }

  window.OrbitIcons = {
    get,
    brand,
    empty
  };
})();
