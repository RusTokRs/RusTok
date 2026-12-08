(() => {
  const protocol = __FLY_PROTOCOL__;
  const instanceId = __FLY_INSTANCE__;
  const configuredGeometryLimit = __FLY_MAX_GEOMETRY_COMPONENTS__;
  const maxGeometryComponents = Number.isSafeInteger(configuredGeometryLimit)
    && configuredGeometryLimit > 0
    ? configuredGeometryLimit
    : 4096;
  let sequence = 0;
  let measureScheduled = false;
  let pointerScheduled = false;
  let pendingPointerSample = null;
  let dragFrame = null;
  let dragEpoch = 0;
  let lastDragPoint = null;
  let pageHidden = false;
  let pointerOutsideViewport = false;

  const send = (type, payload = {}) => {
    if (pageHidden) return;
    parent.postMessage(JSON.stringify({
      protocol,
      instance_id: instanceId,
      sequence: ++sequence,
      message: { type, ...payload },
    }), '*');
  };

  const componentAt = (target) => target instanceof Element
    ? target.closest('[data-fly-component-id]')
    : null;

  const point = (event) => ({ x: event.clientX, y: event.clientY });

  const acceptsTextInput = (target) => {
    if (!(target instanceof Element)) return false;
    const tag = target.tagName.toLowerCase();
    if (['input', 'textarea', 'select'].includes(tag)) return true;
    for (let element = target; element; element = element.parentElement) {
      const value = element.getAttribute('contenteditable')?.toLowerCase();
      if (value === '' || value === 'true' || value === 'plaintext-only') return true;
      if (value === 'false') return false;
    }
    return false;
  };

  // Physical-key token for a `KeyboardEvent.code`, mirroring `fly_ui::physical_key`.
  const physicalKey = (code) => {
    if (typeof code !== 'string' || code.length === 0) return null;
    if (/^Key[\x00-\x7f]$/.test(code)) return code.slice(3).toLowerCase();
    return {
      Escape: 'escape',
      Delete: 'delete',
      Backspace: 'backspace',
      ArrowUp: 'arrowup',
      ArrowDown: 'arrowdown',
    }[code] ?? null;
  };

  // Must stay in step with `fly_ui::resolve_editor_shortcut`, including the layout fallback:
  // `event.key` is the character produced by the active layout, so a Cyrillic layout reports `я`
  // for Ctrl+Z (leaving this side without `preventDefault`, so the browser's own behaviour runs on
  // top of the editor's undo), while `event.code` still reports `KeyZ`. The code is consulted only
  // when the character did not match, so a layout that does produce a matching character — QWERTZ
  // reports `key: 'z'` with `code: 'KeyY'` — keeps its current behaviour.
  const editorShortcut = (event, editingText) => {
    // Rust str::trim uses Unicode White_Space, not ECMAScript trim (which
    // includes BOM but excludes NEL). Match Rust's ASCII-only case folding too.
    const key = event.key.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '')
      .replace(/[A-Z]/g, (letter) => letter.toLowerCase());
    if (event.isComposing || event.getModifierState('AltGraph')
      || ['dead', 'process', 'unidentified'].includes(key)) return false;
    const primary = event.ctrlKey || event.metaKey;
    const match = (token) => {
      if (token === 'escape') return 'escape';
      if (primary && ['s', 'z', 'y', 'c', 'x', 'v', 'd'].includes(token)) return token;
      if (!primary && ['delete', 'backspace'].includes(token)) return token;
      if (event.altKey && ['arrowup', 'arrowdown'].includes(token)) return token;
      return null;
    };
    // Select the character binding before applying text/repeat restrictions.
    // Falling back after a restriction could select a different physical binding.
    const shortcut = match(key) ?? match(physicalKey(event.code));
    if (shortcut === null) return false;
    if (editingText && !['s', 'escape'].includes(shortcut)) return false;
    return !(event.repeat && ['s', 'd'].includes(shortcut));
  };

  const reportViewport = () => send('viewport_changed', {
    width: Math.max(0, Math.round(window.innerWidth)),
    height: Math.max(0, Math.round(window.innerHeight)),
    scroll_x: window.scrollX,
    scroll_y: window.scrollY,
    zoom: 1,
  });

  const measure = () => {
    measureScheduled = false;
    const nodes = document.querySelectorAll('[data-fly-component-id]');
    if (nodes.length > maxGeometryComponents) {
      send('geometry_snapshot', {
        components: [],
        resource_limit: {
          kind: 'geometry_components',
          limit: maxGeometryComponents,
          observed: nodes.length,
        },
      });
      return;
    }
    const components = Array.from(nodes).map((element) => {
      const rect = element.getBoundingClientRect();
      // Drop insertion follows the parent layout's main flow axis, not always the
      // vertical axis. This keeps the SSR adapter aligned with fly-web hit testing.
      let layoutParent = element.parentElement;
      let parentStyle = layoutParent ? getComputedStyle(layoutParent) : null;
      while (layoutParent && parentStyle?.display === 'contents') {
        layoutParent = layoutParent.parentElement;
        parentStyle = layoutParent ? getComputedStyle(layoutParent) : null;
      }
      const parentElement = element.parentElement?.closest('[data-fly-component-id]');
      const elementStyle = getComputedStyle(element);
      const writingMode = parentStyle?.writingMode || elementStyle.writingMode;
      const verticalWriting = writingMode.startsWith('vertical-') ||
        writingMode.startsWith('sideways-');
      const inlineAxis = verticalWriting ? 'vertical' : 'horizontal';
      const blockAxis = verticalWriting ? 'horizontal' : 'vertical';
      // sideways-lr rotates horizontal text counterclockwise, so its LTR inline flow
      // starts at the bottom. RTL reverses that inline flow, not the block flow.
      const inlineReverse = ((parentStyle?.direction ?? elementStyle.direction) === 'rtl')
        !== (writingMode === 'sideways-lr');
      const blockReverse = verticalWriting && writingMode.endsWith('-rl');
      let followsInline = elementStyle.display.startsWith('inline') ||
        elementStyle.display === 'table-cell';
      let flexReverse = false;
      if (parentStyle && ['flex', 'inline-flex'].includes(parentStyle.display)) {
        const direction = parentStyle.flexDirection;
        followsInline = direction.startsWith('row');
        flexReverse = direction.endsWith('reverse');
      } else if (parentStyle && ['grid', 'inline-grid'].includes(parentStyle.display)) {
        followsInline = !parentStyle.gridAutoFlow.split(' ').includes('column');
      }
      const dropAxis = followsInline ? inlineAxis : blockAxis;
      const dropReverse = (followsInline ? inlineReverse : blockReverse) !== flexReverse;
      return {
        component_id: element.dataset.flyComponentId,
        parent_component_id: parentElement?.dataset.flyComponentId ?? null,
        index: Number.parseInt(element.dataset.flyIndex ?? '0', 10) || 0,
        drop_axis: dropAxis,
        drop_reverse: dropReverse,
        rect: { left: rect.left, top: rect.top, width: rect.width, height: rect.height },
      };
    });
    send('geometry_snapshot', { components });
  };

  const scheduleMeasure = () => {
    if (measureScheduled) return;
    measureScheduled = true;
    requestAnimationFrame(measure);
  };

  const cancelScheduledDrag = () => {
    dragEpoch += 1;
    lastDragPoint = null;
    if (dragFrame !== null) {
      cancelAnimationFrame(dragFrame);
      dragFrame = null;
    }
  };

  const scheduleDragPoint = (position, epoch = dragEpoch) => {
    if (epoch !== dragEpoch) return;
    lastDragPoint = { position, epoch };
    if (dragFrame !== null) return;
    dragFrame = requestAnimationFrame(() => {
      dragFrame = null;
      const sample = lastDragPoint;
      lastDragPoint = null;
      if (!sample || sample.epoch !== dragEpoch) return;
      send('drag_moved', { position: sample.position });
    });
  };

  const finishDrag = (position) => {
    cancelScheduledDrag();
    send('drop_requested', { position });
  };

  const announce = () => {
    reportViewport();
    scheduleMeasure();
    send('ready');
  };

  // The parent requests a fresh snapshot after subscribing. This also covers hydration
  // where the iframe's initial load/announce can precede the parent's message listener.
  let lastParentSequence = 0;
  window.addEventListener('message', (event) => {
    if (event.source !== parent || typeof event.data !== 'string') return;
    let envelope;
    try {
      envelope = JSON.parse(event.data);
    } catch (_) {
      return;
    }
    if (
      envelope?.protocol !== protocol ||
      envelope?.instance_id !== instanceId ||
      !Number.isSafeInteger(envelope?.sequence) ||
      envelope.sequence <= lastParentSequence
    ) return;
    lastParentSequence = envelope.sequence;
    if (envelope.message?.type === 'request_snapshot') announce();
  });

  // The canvas previews author content and must never navigate. Following an authored link or
  // submitting an authored form replaces the `srcdoc` document with a foreign page: the bridge
  // goes with it, the parent resets `lastSequence`/geometry on the iframe `load`, and the operator
  // is left looking at a page the editor cannot instrument. Neither existing barrier stops it —
  // the srcdoc CSP does not cover `form-action` (it is not part of `default-src`) and document
  // navigation has no CSP directive with real browser support, while the `sandbox` attribute only
  // removes the popup/top-level variants. Selection is unaffected: `preventDefault` cancels the
  // navigation without stopping the bubble-phase listener below.
  document.addEventListener('click', (event) => {
    if (!(event.target instanceof Element)) return;
    if (event.target.closest('a[href], area[href]')) event.preventDefault();
  }, { capture: true });
  document.addEventListener('submit', (event) => {
    event.preventDefault();
  }, { capture: true });

  document.addEventListener('click', (event) => {
    const component = componentAt(event.target);
    // Selection is owned by the host. A local iframe attribute becomes stale when the
    // component is selected from the layer tree or another host control.
    send('focus_requested', { component_id: component?.dataset.flyComponentId ?? null });
  });

  document.addEventListener('pointerover', (event) => {
    const component = componentAt(event.target);
    send('hover_requested', { component_id: component?.dataset.flyComponentId ?? null });
  });
  const handleCanvasPointerLeave = () => {
    if (pointerOutsideViewport) return;
    pointerOutsideViewport = true;
    pendingPointerSample = null;
    pointerScheduled = false;
    cancelScheduledDrag();
    send('hover_requested', { component_id: null });
    send('cancel_drag_requested');
  };
  document.addEventListener('pointerleave', handleCanvasPointerLeave);
  document.addEventListener('pointerout', (event) => {
    if (event.relatedTarget === null) handleCanvasPointerLeave();
  }, { passive: true });
  document.addEventListener('mouseout', (event) => {
    if (event.relatedTarget === null) handleCanvasPointerLeave();
  }, { passive: true });
  document.addEventListener('pointermove', (event) => {
    if (
      event.clientX < 0 ||
      event.clientX >= window.innerWidth ||
      event.clientY < 0 ||
      event.clientY >= window.innerHeight
    ) {
      handleCanvasPointerLeave();
      return;
    }
    pointerOutsideViewport = false;
    pendingPointerSample = {
      drag_epoch: dragEpoch,
      pointer_id: event.pointerId,
      kind: ['mouse', 'touch', 'pen'].includes(event.pointerType)
        ? event.pointerType
        : 'unknown',
      position: point(event),
      buttons: event.buttons,
      primary: event.isPrimary,
    };
    if (pointerScheduled) return;
    pointerScheduled = true;
    requestAnimationFrame(() => {
      pointerScheduled = false;
      const pending = pendingPointerSample;
      pendingPointerSample = null;
      if (!pending) return;
      const { drag_epoch: epoch, ...sample } = pending;
      send('pointer_moved', { sample });
      scheduleDragPoint(sample.position, epoch);
    });
  }, { passive: true });
  document.addEventListener('pointerup', (event) => {
    if (pointerOutsideViewport) {
      cancelScheduledDrag();
      return;
    }
    finishDrag(point(event));
  }, { passive: true });
  document.addEventListener('pointercancel', () => {
    cancelScheduledDrag();
    send('cancel_drag_requested');
  }, { passive: true });

  document.addEventListener('dragover', (event) => {
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = 'move';
    scheduleDragPoint(point(event));
  });
  document.addEventListener('drop', (event) => {
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = 'move';
    finishDrag(point(event));
  });
  document.addEventListener('keydown', (event) => {
    const editingText = acceptsTextInput(event.target);
    if (!editorShortcut(event, editingText)) return;
    event.preventDefault();
    send('key_stroke', {
      stroke: {
        key: event.key,
        code: event.code || null,
        modifiers: {
          shift: event.shiftKey,
          alt: event.altKey,
          control: event.ctrlKey,
          meta: event.metaKey,
        },
        repeat: event.repeat,
        editing_text: editingText,
      },
    });
  });

  const observer = new ResizeObserver(scheduleMeasure);
  observer.observe(document.documentElement);
  document.querySelectorAll('[data-fly-component-id]').forEach((node) => observer.observe(node));
  document.addEventListener('scroll', scheduleMeasure, { capture: true, passive: true });
  window.addEventListener('resize', () => { reportViewport(); scheduleMeasure(); }, { passive: true });
  window.addEventListener('scroll', () => { reportViewport(); scheduleMeasure(); }, { passive: true });

  window.addEventListener('pagehide', () => {
    cancelScheduledDrag();
    send('teardown');
    pageHidden = true;
  });
  window.addEventListener('pageshow', (event) => {
    if (!event.persisted) return;
    pageHidden = false;
    announce();
    scheduleMeasure();
  });

  announce();
  setTimeout(announce, 0);
  setTimeout(announce, 100);
})();
