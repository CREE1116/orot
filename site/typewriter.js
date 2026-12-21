// Procedural mechanical typewriter audio + head-strike tactile pulse (zero external assets)
(function (global) {
  let ctx = null;
  let noiseBuf = null;
  let enabled = true;

  try {
    const saved = localStorage.getItem('orot-sound');
    if (saved !== null) enabled = saved === 'on';
  } catch (e) {}

  function ensureCtx() {
    if (!ctx) {
      const AC = global.AudioContext || global.webkitAudioContext;
      if (!AC) return null;
      ctx = new AC();
    }
    if (ctx.state === 'suspended') {
      ctx.resume().catch(() => {});
    }
    if (!noiseBuf && ctx) {
      const len = Math.floor(ctx.sampleRate * 0.08);
      noiseBuf = ctx.createBuffer(1, len, ctx.sampleRate);
      const data = noiseBuf.getChannelData(0);
      for (let i = 0; i < len; i++) {
        data[i] = (Math.random() * 2 - 1) * Math.exp(-i / (ctx.sampleRate * 0.012));
      }
    }
    return ctx;
  }

  function playKey(kind) {
    if (!enabled) return;
    const ac = ensureCtx();
    if (!ac) return;
    const now = ac.currentTime;
    const jitter = 0.92 + Math.random() * 0.16;

    if (kind === 'enter') {
      // Crisp carriage-return bell ding + paper feed click
      const osc1 = ac.createOscillator();
      const osc2 = ac.createOscillator();
      const gain = ac.createGain();
      osc1.type = 'sine';
      osc2.type = 'triangle';
      osc1.frequency.setValueAtTime(2180 * (0.99 + Math.random() * 0.02), now);
      osc2.frequency.setValueAtTime(4360, now);
      gain.gain.setValueAtTime(0.001, now);
      gain.gain.exponentialRampToValueAtTime(0.11, now + 0.005);
      gain.gain.exponentialRampToValueAtTime(0.0008, now + 0.42);
      osc1.connect(gain);
      osc2.connect(gain);
      gain.connect(ac.destination);
      osc1.start(now);
      osc2.start(now);
      osc1.stop(now + 0.44);
      osc2.stop(now + 0.44);
    }

    // Mechanical typebar impact (filtered noise burst)
    const src = ac.createBufferSource();
    src.buffer = noiseBuf;
    const bp = ac.createBiquadFilter();
    bp.type = 'bandpass';
    if (kind === 'space') {
      bp.frequency.setValueAtTime(520 * jitter, now);
      bp.Q.setValueAtTime(1.1, now);
    } else if (kind === 'backspace') {
      bp.frequency.setValueAtTime(1150 * jitter, now);
      bp.Q.setValueAtTime(2.0, now);
    } else {
      bp.frequency.setValueAtTime(1950 * jitter, now);
      bp.Q.setValueAtTime(1.4, now);
    }

    const ng = ac.createGain();
    const peak = kind === 'space' ? 0.24 : (kind === 'backspace' ? 0.15 : 0.20);
    ng.gain.setValueAtTime(peak, now);
    ng.gain.exponentialRampToValueAtTime(0.001, now + (kind === 'space' ? 0.048 : 0.032));

    src.connect(bp);
    bp.connect(ng);
    ng.connect(ac.destination);
    src.start(now);
    src.stop(now + 0.06);

    // Metallic hammer click transient
    const click = ac.createOscillator();
    const cg = ac.createGain();
    click.type = 'triangle';
    const baseFreq = kind === 'space' ? 145 : (kind === 'backspace' ? 320 : 420);
    click.frequency.setValueAtTime(baseFreq * jitter, now);
    click.frequency.exponentialRampToValueAtTime(75, now + 0.022);
    cg.gain.setValueAtTime(kind === 'space' ? 0.16 : 0.11, now);
    cg.gain.exponentialRampToValueAtTime(0.001, now + 0.024);
    click.connect(cg);
    cg.connect(ac.destination);
    click.start(now);
    click.stop(now + 0.028);
  }

  function strikeVisual(stageEl) {
    if (!stageEl) return;
    stageEl.classList.remove('is-striking');
    // Force reflow so rapid consecutive strikes re-trigger cleanly
    void stageEl.offsetWidth;
    stageEl.classList.add('is-striking');
    clearTimeout(stageEl._strikeT);
    stageEl._strikeT = setTimeout(() => stageEl.classList.remove('is-striking'), 90);
  }

  function isEnabled() {
    return enabled;
  }

  function setEnabled(next) {
    enabled = !!next;
    try { localStorage.setItem('orot-sound', enabled ? 'on' : 'off'); } catch (e) {}
    if (enabled) playKey('char');
    return enabled;
  }

  function toggle() {
    return setEnabled(!enabled);
  }

  global.OrotTypewriter = {
    playKey,
    strikeVisual,
    isEnabled,
    setEnabled,
    toggle
  };
})(window);
