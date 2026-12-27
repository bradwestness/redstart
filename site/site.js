/* Redstart Project Site — Shared UI Interactions
 * 1. Theme toggle synced cleanly with system preference
 * 2. Quick-install OS tabs & clipboard copy
 * 3. Restrained hero treeline parallax & right-edge trail rail scroll-spy
 * 4. 3D Cover Flow screenshot carousel & zoom lightbox
 */
(() => {
  "use strict";

  /* ------------------------------------------------------------------
     1. Theme toggle
     ------------------------------------------------------------------ */
  const THEME_KEY = "theme";
  const root = document.documentElement;
  const themeBtn = document.getElementById("theme-toggle");
  const lightQuery = globalThis.matchMedia
    ? globalThis.matchMedia("(prefers-color-scheme: light)")
    : null;

  function getSystemTheme() {
    return lightQuery && lightQuery.matches ? "light" : "dark";
  }

  function getEffectiveTheme() {
    return root.getAttribute("data-theme") || getSystemTheme();
  }

  function saveTheme(val) {
    try {
      if (val) localStorage.setItem(THEME_KEY, val);
      else localStorage.removeItem(THEME_KEY);
    } catch {
      /* ignore storage errors in restricted browsing modes */
    }
  }

  const themedImgs = Array.from(document.querySelectorAll("img[data-src-dark][data-src-light]"));
  let activeLightboxSourceImg = null;
  const lb = document.getElementById("lightbox");
  const lbImg = document.getElementById("lightbox-img");

  function syncThemeImages() {
    const isLight = getEffectiveTheme() === "light";
    themedImgs.forEach((img) => {
      const nextSrc = isLight ? img.dataset.srcLight : img.dataset.srcDark;
      if (nextSrc && img.getAttribute("src") !== nextSrc) img.setAttribute("src", nextSrc);
    });
    if (activeLightboxSourceImg && lb && lb.open && lbImg) {
      const nextLb = isLight
        ? activeLightboxSourceImg.dataset.srcLight
        : activeLightboxSourceImg.dataset.srcDark;
      if (nextLb) lbImg.src = nextLb;
    }
  }

  if (themeBtn) {
    themeBtn.addEventListener("click", () => {
      const target = getEffectiveTheme() === "dark" ? "light" : "dark";
      if (target === getSystemTheme()) {
        root.removeAttribute("data-theme");
        saveTheme(null);
      } else {
        root.setAttribute("data-theme", target);
        saveTheme(target);
      }
      syncThemeImages();
    });
  }

  if (lightQuery && lightQuery.addEventListener) {
    lightQuery.addEventListener("change", () => {
      const explicit = root.getAttribute("data-theme");
      if (explicit && explicit === getSystemTheme()) {
        root.removeAttribute("data-theme");
        saveTheme(null);
      }
      syncThemeImages();
    });
  }
  syncThemeImages();

  /* ------------------------------------------------------------------
     2. Install tabs & copy button
     ------------------------------------------------------------------ */
  const installTabs = Array.from(document.querySelectorAll(".install-tab"));
  const installCode = document.getElementById("install-cmd-code");
  const installCopyBtn = document.getElementById("install-copy-btn");
  const installCopyLabel = installCopyBtn
    ? installCopyBtn.querySelector(".install-copy-label")
    : null;
  let copyResetTimer = null;

  installTabs.forEach((tab) => {
    tab.addEventListener("click", () => {
      installTabs.forEach((t) => {
        const active = t === tab;
        t.classList.toggle("active", active);
        t.setAttribute("aria-selected", active ? "true" : "false");
      });
      if (installCode) installCode.textContent = tab.dataset.cmd || "";
    });
  });

  if (installCopyBtn && installCode) {
    installCopyBtn.addEventListener("click", () => {
      const text = installCode.textContent || "";
      if (!text) return;
      const markCopied = () => {
        installCopyBtn.classList.add("copied");
        if (installCopyLabel) installCopyLabel.textContent = "Copied";
        if (copyResetTimer) clearTimeout(copyResetTimer);
        copyResetTimer = setTimeout(() => {
          installCopyBtn.classList.remove("copied");
          if (installCopyLabel) installCopyLabel.textContent = "Copy";
        }, 1600);
      };
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(markCopied).catch(markCopied);
      } else {
        markCopied();
      }
    });
  }

  /* ------------------------------------------------------------------
     3. Restrained Woodland Horizon Parallax & Trail Rail Scroll-Spy
     ------------------------------------------------------------------ */
  const reducedMotionQuery = globalThis.matchMedia
    ? globalThis.matchMedia("(prefers-reduced-motion: reduce)")
    : null;
  const sections = Array.from(document.querySelectorAll("[data-track-section]"));
  const railStops = Array.from(document.querySelectorAll(".trail-stop"));
  const railProgress = document.getElementById("trail-progress");
  const parallaxLayers = Array.from(document.querySelectorAll("[data-parallax]")).map((el) => ({
    el,
    speed: parseFloat(el.getAttribute("data-parallax") || "0"),
  }));

  let scrollRafPending = false;
  let lastActiveSection = "";

  function clamp(val, min, max) {
    return Math.max(min, Math.min(max, val));
  }

  function updateScrollEffects() {
    scrollRafPending = false;
    const scrollY = globalThis.scrollY || globalThis.pageYOffset || 0;
    const vh = globalThis.innerHeight || 800;
    const docHeight = Math.max(1, document.documentElement.scrollHeight - vh);
    const progress = clamp(scrollY / docHeight, 0, 1);

    if (railProgress) {
      railProgress.style.height = `${(progress * 100).toFixed(1)}%`;
    }

    if (sections.length > 0 && railStops.length > 0) {
      const refLine = vh * 0.36;
      let activeId = sections[0].getAttribute("data-track-section") || "";

      if (progress >= 0.97) {
        activeId = sections[sections.length - 1].getAttribute("data-track-section") || activeId;
      } else {
        for (let i = 0; i < sections.length; i++) {
          if (sections[i].getBoundingClientRect().top <= refLine) {
            activeId = sections[i].getAttribute("data-track-section") || activeId;
          }
        }
      }

      if (activeId !== lastActiveSection) {
        lastActiveSection = activeId;
        railStops.forEach((stop) => {
          stop.classList.toggle("is-active", stop.getAttribute("data-section") === activeId);
        });
      }
    }

    if (reducedMotionQuery && reducedMotionQuery.matches) {
      parallaxLayers.forEach((item) => {
        item.el.style.transform = "";
      });
      return;
    }

    if (scrollY < vh * 1.4) {
      parallaxLayers.forEach((item) => {
        const shiftY = clamp(scrollY * item.speed * 0.16, 0, 22);
        item.el.style.transform = `translate3d(0, ${shiftY.toFixed(1)}px, 0)`;
      });
    }
  }

  function scheduleScrollUpdate() {
    if (!scrollRafPending) {
      scrollRafPending = true;
      requestAnimationFrame(updateScrollEffects);
    }
  }

  if (sections.length > 0 || parallaxLayers.length > 0) {
    globalThis.addEventListener("scroll", scheduleScrollUpdate, { passive: true });
    globalThis.addEventListener("resize", scheduleScrollUpdate, { passive: true });
    if (reducedMotionQuery && reducedMotionQuery.addEventListener) {
      reducedMotionQuery.addEventListener("change", scheduleScrollUpdate);
    }
    updateScrollEffects();
  }

  /* ------------------------------------------------------------------
     4. 3D Cover Flow Screenshot Showcase & Lightbox
     ------------------------------------------------------------------ */
  const carousel = document.getElementById("showcase-carousel");
  if (!carousel) return;

  const stage = carousel.querySelector(".coverflow-stage");
  const slides = Array.from(document.querySelectorAll("#carousel-track > .carousel-slide"));
  const tabs = Array.from(document.querySelectorAll(".showcase-tab"));
  const ticks = Array.from(document.querySelectorAll(".coverflow-tick"));
  const scrubber = document.getElementById("coverflow-scrubber");
  const prevBtn = document.getElementById("carousel-prev");
  const nextBtn = document.getElementById("carousel-next");
  const counter = document.getElementById("carousel-counter");
  const cfTitle = document.getElementById("coverflow-title");
  const cfDesc = document.getElementById("coverflow-desc");
  const total = slides.length;
  let index = 0;
  let suppressNextClick = false;

  slides.forEach((slide) => {
    slide.querySelectorAll("img").forEach((img) => {
      img.setAttribute("draggable", "false");
    });
  });

  function wrapIndex(n) {
    return ((n % total) + total) % total;
  }

  function signedOffset(i, active, n) {
    let diff = i - active;
    const half = n / 2;
    while (diff > half) diff -= n;
    while (diff <= -half) diff += n;
    return diff;
  }

  function clearInlineSlideStyles() {
    slides.forEach((slide) => {
      slide.style.transform = "";
      slide.style.opacity = "";
      slide.style.filter = "";
      slide.style.zIndex = "";
      slide.style.pointerEvents = "";
    });
  }

  function updateMetaUi(activeIdx, scrubberVal) {
    const curSlide = slides[activeIdx];
    if (curSlide) {
      if (cfTitle) cfTitle.textContent = curSlide.dataset.title || "";
      if (cfDesc) cfDesc.textContent = curSlide.dataset.desc || "";
    }
    tabs.forEach((t, i) => {
      const active = i === activeIdx;
      t.classList.toggle("active", active);
      t.setAttribute("aria-selected", active ? "true" : "false");
    });
    const activeTab = tabs[activeIdx];
    const tabBar = activeTab ? activeTab.parentElement : null;
    if (activeTab && tabBar && tabBar.scrollWidth > tabBar.clientWidth) {
      const tabRect = activeTab.getBoundingClientRect();
      const barRect = tabBar.getBoundingClientRect();
      const targetLeft =
        tabBar.scrollLeft + (tabRect.left - barRect.left) - (tabBar.clientWidth - tabRect.width) / 2;
      tabBar.scrollTo({ left: Math.max(0, targetLeft), behavior: "smooth" });
    }
    ticks.forEach((tk, i) => {
      tk.classList.toggle("active", i === activeIdx);
    });
    if (counter) counter.textContent = `${activeIdx + 1} / ${total}`;
    if (scrubber && typeof scrubberVal === "number") {
      scrubber.value = String(scrubberVal);
    }
  }

  function renderContinuous(pos, circular) {
    const isCompact = globalThis.innerWidth <= 780;
    const x1 = isCompact ? 34 : 48;
    const x2 = isCompact ? 56 : 76;
    const z1 = isCompact ? 130 : 150;
    const rot1 = isCompact ? 30 : 38;
    slides.forEach((slide, i) => {
      const d = circular ? signedOffset(i, pos, total) : (i - pos);
      const ad = Math.abs(d);
      const sign = d < 0 ? -1 : 1;
      let tx, tz, ry, sc, op, br;
      if (ad <= 1) {
        tx = sign * x1 * ad;
        tz = -z1 * ad;
        ry = -sign * rot1 * ad;
        sc = 1 - 0.2 * ad;
        op = 1 - 0.22 * ad;
        br = 1 - 0.24 * ad;
      } else if (ad <= 2) {
        const t1 = ad - 1;
        tx = sign * (x1 + (x2 - x1) * t1);
        tz = -z1 - (290 - z1) * t1;
        ry = -sign * (rot1 + (50 - rot1) * t1);
        sc = 0.8 - 0.16 * t1;
        op = isCompact ? Math.max(0, 0.78 * (1 - t1)) : (0.78 - 0.42 * t1);
        br = 0.76 - 0.2 * t1;
      } else {
        const t2 = Math.min(1, ad - 2);
        tx = sign * (x2 + 10 * t2);
        tz = -290 - 90 * t2;
        ry = -sign * 50;
        sc = 0.64 - 0.1 * t2;
        op = isCompact ? 0 : Math.max(0, 0.36 * (1 - t2));
        br = 0.56;
      }
      slide.style.transform =
        `translate3d(calc(-50% + ${tx.toFixed(2)}%), -50%, ${tz.toFixed(1)}px) ` +
        `rotateY(${ry.toFixed(2)}deg) scale(${sc.toFixed(3)})`;
      slide.style.opacity = op.toFixed(3);
      slide.style.filter = `brightness(${br.toFixed(3)})`;
      slide.style.zIndex = String(Math.max(1, Math.round(30 - ad * 10)));
      slide.style.pointerEvents = ad > 2.2 ? "none" : "auto";
      slide.classList.toggle("is-active", ad < 0.35);
    });
    const nearest = circular
      ? wrapIndex(Math.round(pos))
      : Math.max(0, Math.min(total - 1, Math.round(pos)));
    updateMetaUi(nearest, circular ? Math.max(0, Math.min(total - 1, nearest)) : pos);
  }

  function goTo(nextIdx) {
    if (!total) return;
    index = wrapIndex(nextIdx);
    carousel.classList.remove("is-scrubbing");
    clearInlineSlideStyles();
    slides.forEach((slide, i) => {
      const off = signedOffset(i, index, total);
      const pos = Math.abs(off) >= 3 ? "hidden" : String(off);
      slide.dataset.pos = pos;
      slide.classList.toggle("is-active", off === 0);
      slide.setAttribute("aria-hidden", off === 0 ? "false" : "true");
      slide.title = off === 0 ? "" : `Show ${slide.dataset.title || "slide"}`;
    });
    updateMetaUi(index, index);
  }

  const lbClose = document.getElementById("lightbox-close");

  function openLightbox(img) {
    if (!lb || !lbImg || !img) return;
    activeLightboxSourceImg = img;
    lbImg.src = img.src;
    lbImg.alt = img.alt || "";
    lb.showModal();
  }

  slides.forEach((slide, i) => {
    slide.addEventListener("click", (ev) => {
      if (suppressNextClick) {
        suppressNextClick = false;
        ev.preventDefault();
        return;
      }
      if (i !== index) {
        ev.preventDefault();
        goTo(i);
        return;
      }
      const img = ev.target.closest ? ev.target.closest(".zoomable") : null;
      if (img) openLightbox(img);
    });
  });

  document
    .querySelectorAll(
      ".hands-free-showcase .zoomable, .private-shell-showcase .zoomable, .virtual-browser-showcase .zoomable, .spotlight-stage .zoomable, .setup-mini-phone .zoomable",
    )
    .forEach((img) => {
      img.addEventListener("click", () => { openLightbox(img); });
    });

  /* ------------------------------------------------------------------
     5. Contextual Feature Spotlight Platform Switchers (Web / Android / iOS)
     ------------------------------------------------------------------ */
  document.querySelectorAll("[data-platform-switcher]").forEach((switcher) => {
    const switchTabs = Array.from(switcher.querySelectorAll("[data-platform-tab]"));
    const panels = Array.from(switcher.querySelectorAll("[data-platform-panel]"));
    if (!switchTabs.length || !panels.length) return;

    const activatePlatform = (target) => {
      switchTabs.forEach((tab) => {
        const active = tab.dataset.platformTab === target;
        tab.classList.toggle("active", active);
        tab.setAttribute("aria-selected", active ? "true" : "false");
        tab.tabIndex = active ? 0 : -1;
      });
      panels.forEach((panel) => {
        const active = panel.dataset.platformPanel === target;
        panel.hidden = !active;
        panel.classList.toggle("is-active", active);
      });
    };

    switchTabs.forEach((tab, idx) => {
      tab.addEventListener("click", () => {
        if (tab.dataset.platformTab) activatePlatform(tab.dataset.platformTab);
      });
      tab.addEventListener("keydown", (ev) => {
        if (ev.key !== "ArrowLeft" && ev.key !== "ArrowRight") return;
        ev.preventDefault();
        const nextIdx = (idx + (ev.key === "ArrowRight" ? 1 : -1) + switchTabs.length) % switchTabs.length;
        const nextTab = switchTabs[nextIdx];
        if (nextTab && nextTab.dataset.platformTab) {
          activatePlatform(nextTab.dataset.platformTab);
          nextTab.focus();
        }
      });
    });
  });

  tabs.forEach((t, i) => {
    t.addEventListener("click", () => { goTo(i); });
  });
  if (prevBtn) prevBtn.addEventListener("click", () => { goTo(index - 1); });
  if (nextBtn) nextBtn.addEventListener("click", () => { goTo(index + 1); });

  if (scrubber) {
    scrubber.max = String(Math.max(0, total - 1));
    scrubber.addEventListener("input", () => {
      const v = parseFloat(scrubber.value);
      if (Number.isNaN(v)) return;
      carousel.classList.add("is-scrubbing");
      renderContinuous(v, false);
    });
    const snapScrubber = () => {
      const v = parseFloat(scrubber.value);
      goTo(Number.isNaN(v) ? index : Math.round(v));
    };
    scrubber.addEventListener("change", snapScrubber);
    scrubber.addEventListener("pointerup", snapScrubber);
  }

  if (stage) {
    let dragging = false;
    let dragMoved = false;
    let dragPointerId = null;
    let dragStartX = 0;
    let dragStartY = 0;
    let dragCurrentPos = 0;
    let dragAxisLocked = null;

    stage.addEventListener("pointerdown", (ev) => {
      if (ev.pointerType === "mouse" && ev.button !== 0) return;
      dragging = true;
      dragMoved = false;
      dragAxisLocked = null;
      dragPointerId = ev.pointerId;
      dragStartX = ev.clientX;
      dragStartY = ev.clientY;
      dragCurrentPos = index;
    });

    stage.addEventListener("pointermove", (ev) => {
      if (!dragging || ev.pointerId !== dragPointerId) return;
      const dx = ev.clientX - dragStartX;
      const dy = ev.clientY - dragStartY;
      if (!dragAxisLocked) {
        if (Math.abs(dx) < 8 && Math.abs(dy) < 8) return;
        if (Math.abs(dy) > Math.abs(dx) * 1.15) {
          dragging = false;
          return;
        }
        dragAxisLocked = "x";
        dragMoved = true;
        carousel.classList.add("is-scrubbing");
        try {
          stage.setPointerCapture(ev.pointerId);
        } catch {
          /* ignore if pointer capture is unsupported */
        }
      }
      const stepPx = Math.max(160, stage.clientWidth * 0.3);
      dragCurrentPos = index - (dx / stepPx);
      renderContinuous(dragCurrentPos, true);
    });

    const endDrag = (ev) => {
      if (!dragging || (dragPointerId !== null && ev.pointerId !== dragPointerId)) return;
      const dx = ev.clientX - dragStartX;
      dragging = false;
      dragPointerId = null;
      if (dragMoved) {
        suppressNextClick = true;
        setTimeout(() => { suppressNextClick = false; }, 120);
        let target = Math.round(dragCurrentPos);
        if (target === index && Math.abs(dx) > 40) {
          target = dx < 0 ? index + 1 : index - 1;
        }
        goTo(target);
      }
    };

    stage.addEventListener("pointerup", endDrag);
    stage.addEventListener("pointercancel", endDrag);
  }

  carousel.addEventListener("keydown", (ev) => {
    if (ev.target === scrubber) return;
    if (ev.key === "ArrowLeft") {
      ev.preventDefault();
      goTo(index - 1);
    } else if (ev.key === "ArrowRight") {
      ev.preventDefault();
      goTo(index + 1);
    }
  });

  let lastWheelAt = 0;
  carousel.addEventListener("wheel", (ev) => {
    const delta = Math.abs(ev.deltaX) > Math.abs(ev.deltaY)
      ? ev.deltaX
      : (ev.shiftKey ? ev.deltaY : 0);
    if (Math.abs(delta) < 18) return;
    ev.preventDefault();
    const now = Date.now();
    if (now - lastWheelAt < 280) return;
    lastWheelAt = now;
    goTo(delta > 0 ? index + 1 : index - 1);
  }, { passive: false });

  if (lbClose && lb) lbClose.addEventListener("click", () => { lb.close(); });
  if (lb) {
    lb.addEventListener("click", (ev) => {
      if (ev.target === lb) lb.close();
    });
  }

  const initialSlide = parseInt(
    new URLSearchParams(globalThis.location.search).get("slide") || "0",
    10,
  );
  goTo(Number.isNaN(initialSlide) ? 0 : initialSlide);
})();
