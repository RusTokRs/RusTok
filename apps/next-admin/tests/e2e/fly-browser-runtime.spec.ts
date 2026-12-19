import { expect, Page, test } from '@playwright/test';
import { readFile } from 'node:fs/promises';
import { resolve } from 'node:path';

const adapterPath = resolve(
  process.cwd(),
  '../../crates/ui/fly/browser/assets/fly-browser.js'
);
const canvasRuntimePath = resolve(
  process.cwd(),
  '../../crates/modules/rustok-page-builder/admin/src/editor/canvas_runtime.js'
);

type RuntimeEvent = {
  type: string;
  sequence?: number;
  messageType?: string;
  message?: Record<string, unknown>;
};

type RuntimeMountOptions = {
  maxGeometryComponents?: number;
  snapshotOnRequestOnly?: boolean;
};

async function mountRuntime(
  page: Page,
  canvasBody: string,
  options: RuntimeMountOptions = {}
) {
  const [adapterSource, runtimeTemplate] = await Promise.all([
    readFile(adapterPath, 'utf8'),
    readFile(canvasRuntimePath, 'utf8')
  ]);
  let runtimeSource = runtimeTemplate
    .replaceAll('__FLY_PROTOCOL__', JSON.stringify('fly_iframe'))
    .replaceAll('__FLY_INSTANCE__', JSON.stringify('canvas-a'))
    .replaceAll(
      '__FLY_MAX_GEOMETRY_COMPONENTS__',
      String(options.maxGeometryComponents ?? 4096)
    );
  if (options.snapshotOnRequestOnly) {
    // Suppress only the unsolicited announcements, not the real snapshot handler.
    const startup =
      /  announce\(\);\s+setTimeout\(announce, 0\);\s+setTimeout\(announce, 100\);\s*\}\)\(\);\s*$/;
    if (!startup.test(runtimeSource))
      throw new Error('Canvas bootstrap fixture has drifted');
    runtimeSource = runtimeSource.replace(startup, '})();');
  }

  await page.setContent(`
    <div
      id="fly-root"
      data-fly-browser-root
      data-fly-page-id="home"
      data-fly-revision="rev-1"
      data-fly-project-hash="hash-1"
      data-fly-expected-origin="null"
      data-fly-intent-endpoint="/fly-intent"
    >
      <button
        id="begin-drag"
        type="button"
        data-fly-block-id="hero-block"
        data-fly-action="begin-block-drag"
      >Begin hero drag</button>
      <div id="frame-host" style="position:relative;width:420px;height:260px">
        <iframe
          id="canvas-a-frame"
          data-fly-iframe-canvas
          title="Fly test canvas"
          style="display:block;width:420px;height:260px;border:0"
        ></iframe>
      </div>
    </div>
  `);

  await page.evaluate(
    async ({ adapterSource, runtimeSource, canvasBody, frameFirst }) => {
      const root = document.querySelector('#fly-root');
      const iframe = document.querySelector('#canvas-a-frame');
      if (!(root instanceof HTMLElement))
        throw new Error('Fly root unavailable');
      if (!(iframe instanceof HTMLIFrameElement)) {
        throw new Error('Fly iframe unavailable');
      }

      const events: RuntimeEvent[] = [];
      root.addEventListener('fly:canvas-message', (event) => {
        const detail = (event as CustomEvent).detail;
        events.push({
          type: event.type,
          sequence: detail?.sequence,
          messageType: detail?.message?.type,
          message: detail?.message
        });
      });
      root.addEventListener('fly:browser-intent-response', (event) => {
        events.push({ type: event.type });
      });
      (
        globalThis as typeof globalThis & {
          __flyRuntimeEvents?: RuntimeEvent[];
        }
      ).__flyRuntimeEvents = events;

      const escapedRuntime = runtimeSource.replaceAll('</script', '<\\/script');
      const srcdoc = `<!doctype html><html><head><meta charset="utf-8"><style>html,body{margin:0}*{box-sizing:border-box}</style></head><body>${canvasBody}<script>${escapedRuntime}</script></body></html>`;
      if (frameFirst) {
        const loaded = new Promise<void>((resolve) => {
          iframe.addEventListener('load', () => resolve(), { once: true });
        });
        iframe.srcdoc = srcdoc;
        await loaded;
      }

      const adapterUrl = URL.createObjectURL(
        new Blob([adapterSource], { type: 'text/javascript' })
      );
      try {
        await import(adapterUrl);
      } finally {
        URL.revokeObjectURL(adapterUrl);
      }
      if (!frameFirst) iframe.srcdoc = srcdoc;
    },
    {
      adapterSource,
      runtimeSource,
      canvasBody,
      frameFirst: options.snapshotOnRequestOnly ?? false
    }
  );

  await expect(page.locator('#fly-root')).toHaveAttribute(
    'data-fly-browser-mounted',
    'true'
  );
  await expect(page.locator('#fly-root')).toHaveAttribute(
    'data-fly-canvas-connected',
    'true'
  );
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (
            globalThis as typeof globalThis & {
              __flyRuntimeEvents?: RuntimeEvent[];
            }
          ).__flyRuntimeEvents?.filter(
            (event) => event.messageType === 'geometry_snapshot'
          ).length ?? 0
      )
    )
    .toBeGreaterThan(0);
}

async function geometrySnapshotCount(page: Page) {
  return page.evaluate(
    () =>
      (
        globalThis as typeof globalThis & {
          __flyRuntimeEvents?: RuntimeEvent[];
        }
      ).__flyRuntimeEvents?.filter(
        (event) => event.messageType === 'geometry_snapshot'
      ).length ?? 0
  );
}

test('late mount, remount and iframe load request a canvas snapshot', async ({
  page
}) => {
  await mountRuntime(page, '<div data-fly-component-id="late-target"></div>', {
    snapshotOnRequestOnly: true
  });
  const firstCount = await geometrySnapshotCount(page);

  await page.evaluate(() => {
    const root = document.querySelector('#fly-root');
    if (!root) throw new Error('Fly root unavailable');
    const api = (
      globalThis as typeof globalThis & {
        FlyBrowser?: { mount(root: Element): { stop(): void } };
      }
    ).FlyBrowser;
    if (!api) throw new Error('Fly browser API unavailable');
    api.mount(root).stop();
    api.mount(root);
  });
  await expect(page.locator('#fly-root')).toHaveAttribute(
    'data-fly-canvas-connected',
    'true'
  );
  await expect
    .poll(() => geometrySnapshotCount(page))
    .toBeGreaterThan(firstCount);

  const frame = page.locator('#canvas-a-frame');
  const readyCount = () =>
    page.evaluate(
      () =>
        (
          globalThis as typeof globalThis & {
            __flyRuntimeEvents?: RuntimeEvent[];
          }
        ).__flyRuntimeEvents?.filter((event) => event.messageType === 'ready')
          .length ?? 0
    );
  const readyBeforeReload = await readyCount();
  const beforeReload = await geometrySnapshotCount(page);
  await frame.evaluate((element) => {
    if (!(element instanceof HTMLIFrameElement))
      throw new Error('Fly iframe unavailable');
    element.srcdoc += '<!-- Force a fresh iframe document. -->';
  });
  await expect.poll(readyCount).toBeGreaterThan(readyBeforeReload);
  await expect
    .poll(() => geometrySnapshotCount(page))
    .toBeGreaterThan(beforeReload);
});

async function installDeferredFetch(page: Page) {
  await page.evaluate(() => {
    const requests: unknown[] = [];
    let resolvePending: (() => void) | null = null;
    const scope = globalThis as typeof globalThis & {
      __flyRequests?: unknown[];
      __resolveFlyFetch?: () => void;
    };
    scope.__flyRequests = requests;
    scope.__resolveFlyFetch = () => {
      const resolve = resolvePending;
      resolvePending = null;
      resolve?.();
    };
    globalThis.fetch = async (input, init = {}) => {
      const body =
        typeof init.body === 'string'
          ? JSON.parse(init.body)
          : (init.body ?? null);
      requests.push({
        input: String(input),
        method: init.method ?? 'GET',
        body
      });
      return new Promise<Response>((resolve) => {
        resolvePending = () =>
          resolve(
            new Response(
              JSON.stringify({
                result: { revision_id: 'rev-2', project_hash: 'hash-2' }
              }),
              {
                status: 200,
                headers: { 'content-type': 'application/json' }
              }
            )
          );
      });
    };
  });
}

test('nested scrolling refreshes component geometry and parent overlays', async ({
  page
}) => {
  await mountRuntime(
    page,
    `
      <div id="nested-scroll" style="height:120px;overflow:auto">
        <div style="height:520px;padding-top:180px">
          <section
            data-fly-component-id="nested"
            data-fly-index="0"
            style="height:40px"
          >Nested component</section>
        </div>
      </div>
    `
  );

  await page.evaluate(() => {
    const root = document.querySelector('#fly-root');
    if (!(root instanceof HTMLElement)) throw new Error('Fly root unavailable');
    root.dispatchEvent(
      new CustomEvent('fly:select', {
        bubbles: true,
        detail: { componentId: 'nested' }
      })
    );
  });

  const overlay = page.locator('[data-fly-browser-overlay="selected"]');
  await expect(overlay).toHaveCSS('display', 'block');
  const initialTop = await overlay.evaluate((element) =>
    Number.parseFloat((element as HTMLElement).style.top)
  );
  const initialSnapshots = await geometrySnapshotCount(page);

  await page
    .frameLocator('#canvas-a-frame')
    .locator('#nested-scroll')
    .evaluate((element) => {
      (element as HTMLElement).scrollTop = 96;
    });

  await expect
    .poll(() => geometrySnapshotCount(page))
    .toBeGreaterThan(initialSnapshots);
  await expect
    .poll(() =>
      overlay.evaluate((element) =>
        Number.parseFloat((element as HTMLElement).style.top)
      )
    )
    .toBeLessThan(initialTop - 70);
});

test('leaving the iframe cancels a host-owned drag instead of leaving it armed', async ({
  page
}) => {
  await mountRuntime(
    page,
    `
      <section
        id="drop-target"
        data-fly-component-id="drop-target"
        data-fly-index="0"
        style="width:240px;height:120px"
      >Drop target</section>
    `
  );
  const root = page.locator('#fly-root');
  await page.locator('#begin-drag').click();
  await expect(root).toHaveAttribute('data-fly-dragging', 'block');

  const target = page.frameLocator('#canvas-a-frame').locator('#drop-target');
  const bounds = await target.boundingBox();
  const iframeBounds = await page.locator('#canvas-a-frame').boundingBox();
  if (!bounds || !iframeBounds) throw new Error('Drag geometry unavailable');
  await page.mouse.move(
    bounds.x + bounds.width / 2,
    bounds.y + bounds.height / 2
  );
  await page.mouse.down();
  await page.mouse.move(
    iframeBounds.x + iframeBounds.width + 20,
    iframeBounds.y + iframeBounds.height / 2
  );

  await expect(root).not.toHaveAttribute('data-fly-dragging', 'block');
  await page.mouse.up();
  await expect(
    page.locator('[data-fly-browser-overlay="insertion"]')
  ).toHaveCSS('display', 'none');
});

test('captured iframe pointer leaving its viewport cancels a host-owned drag', async ({
  page
}) => {
  await mountRuntime(
    page,
    `
      <section
        id="drop-target"
        data-fly-component-id="drop-target"
        data-fly-index="0"
        style="width:240px;height:120px"
      >
        Drop target
      </section>
    `
  );
  const root = page.locator('#fly-root');
  await page.locator('#begin-drag').click();
  await expect(root).toHaveAttribute('data-fly-dragging', 'block');

  const target = page.frameLocator('#canvas-a-frame').locator('#drop-target');
  const bounds = await target.boundingBox();
  const iframeBounds = await page.locator('#canvas-a-frame').boundingBox();
  if (!bounds || !iframeBounds) throw new Error('Drag geometry unavailable');
  await page.mouse.move(
    bounds.x + bounds.width / 2,
    bounds.y + bounds.height / 2
  );
  await target.evaluate((element) => {
    const targetElement = element as HTMLElement;
    targetElement.addEventListener(
      'pointerdown',
      (event) =>
        targetElement.setPointerCapture((event as PointerEvent).pointerId),
      { once: true }
    );
  });
  await page.mouse.down();
  await page.mouse.move(
    iframeBounds.x + iframeBounds.width + 20,
    iframeBounds.y + iframeBounds.height / 2
  );

  await expect(root).not.toHaveAttribute('data-fly-dragging', 'block');
  await page.mouse.up();
  await expect(
    page.locator('[data-fly-browser-overlay="insertion"]')
  ).toHaveCSS('display', 'none');
});

test('horizontal flex drop targets use the row axis instead of the vertical default', async ({
  page
}) => {
  await mountRuntime(
    page,
    `
      <div id="row" style="display:flex;flex-direction:row;gap:20px">
        <section
          id="horizontal-target"
          data-fly-component-id="horizontal-target"
          data-fly-index="0"
          style="width:120px;height:120px"
        >Target</section>
        <section
          id="horizontal-next"
          data-fly-component-id="horizontal-next"
          data-fly-index="1"
          style="width:120px;height:120px"
        >Next</section>
      </div>
    `
  );
  await installDeferredFetch(page);
  await page.locator('#begin-drag').click();
  await expect(page.locator('#fly-root')).toHaveAttribute(
    'data-fly-dragging',
    'block'
  );

  await page
    .frameLocator('#canvas-a-frame')
    .locator('#horizontal-target')
    .evaluate((element) => {
      const rect = element.getBoundingClientRect();
      const point = {
        bubbles: true,
        clientX: rect.right - 2,
        clientY: rect.top + rect.height / 2,
        pointerId: 7,
        pointerType: 'mouse',
        isPrimary: true
      };
      element.dispatchEvent(
        new PointerEvent('pointermove', { ...point, buttons: 1 })
      );
      element.dispatchEvent(
        new PointerEvent('pointerup', { ...point, buttons: 0 })
      );
    });

  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (globalThis as typeof globalThis & { __flyRequests?: unknown[] })
            .__flyRequests?.length ?? 0
      )
    )
    .toBe(1);
  const requests = await page.evaluate(
    () =>
      (
        globalThis as typeof globalThis & {
          __flyRequests?: Array<{
            body?: { intent?: string; payload?: Record<string, unknown> };
          }>;
        }
      ).__flyRequests ?? []
  );
  expect(requests[0]).toMatchObject({
    body: {
      intent: 'drop',
      payload: {
        target_component_id: 'horizontal-target',
        position: 'after'
      }
    }
  });

  await page.evaluate(() => {
    (
      globalThis as typeof globalThis & { __resolveFlyFetch?: () => void }
    ).__resolveFlyFetch?.();
  });
});

test('reverse horizontal flex order reverses before and after drop edges', async ({
  page
}) => {
  await mountRuntime(
    page,
    `
      <div id="row-reverse" style="display:flex;flex-direction:row-reverse;gap:20px">
        <section
          id="reverse-target"
          data-fly-component-id="reverse-target"
          data-fly-index="0"
          style="width:120px;height:120px"
        >Target</section>
        <section
          id="reverse-next"
          data-fly-component-id="reverse-next"
          data-fly-index="1"
          style="width:120px;height:120px"
        >Next</section>
      </div>
    `
  );
  await installDeferredFetch(page);
  await page.locator('#begin-drag').click();

  await page
    .frameLocator('#canvas-a-frame')
    .locator('#reverse-target')
    .evaluate((element) => {
      const rect = element.getBoundingClientRect();
      const point = {
        bubbles: true,
        clientX: rect.left + 2,
        clientY: rect.top + rect.height / 2,
        pointerId: 8,
        pointerType: 'mouse',
        isPrimary: true
      };
      element.dispatchEvent(
        new PointerEvent('pointermove', { ...point, buttons: 1 })
      );
      element.dispatchEvent(
        new PointerEvent('pointerup', { ...point, buttons: 0 })
      );
    });

  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (globalThis as typeof globalThis & { __flyRequests?: unknown[] })
            .__flyRequests?.length ?? 0
      )
    )
    .toBe(1);
  const requests = await page.evaluate(
    () =>
      (
        globalThis as typeof globalThis & {
          __flyRequests?: Array<{
            body?: { intent?: string; payload?: Record<string, unknown> };
          }>;
        }
      ).__flyRequests ?? []
  );
  expect(requests[0]).toMatchObject({
    body: {
      intent: 'drop',
      payload: {
        target_component_id: 'reverse-target',
        position: 'after'
      }
    }
  });

  await page.evaluate(() => {
    (
      globalThis as typeof globalThis & { __resolveFlyFetch?: () => void }
    ).__resolveFlyFetch?.();
  });
});

test('vertical-rl block drops follow the right-to-left block order', async ({
  page
}) => {
  await mountRuntime(
    page,
    `
      <div style="width:300px;height:200px;writing-mode:vertical-rl">
        <section id="vertical-target" data-fly-component-id="vertical-target"
          data-fly-index="0" style="width:120px;height:120px">Target</section>
        <section data-fly-component-id="vertical-next"
          data-fly-index="1" style="width:120px;height:120px">Next</section>
      </div>
    `
  );
  await installDeferredFetch(page);
  await page.locator('#begin-drag').click();
  await expect(page.locator('#fly-root')).toHaveAttribute(
    'data-fly-dragging',
    'block'
  );

  // The left edge is the block end in vertical-rl. The same point was
  // treated as the vertical midpoint before the writing-mode-aware axes.
  await page
    .frameLocator('#canvas-a-frame')
    .locator('#vertical-target')
    .evaluate((element) => {
      const rect = element.getBoundingClientRect();
      element.dispatchEvent(
        new PointerEvent('pointerup', {
          bubbles: true,
          clientX: rect.left + 2,
          clientY: rect.top + rect.height / 2,
          pointerType: 'mouse',
          isPrimary: true,
          pointerId: 9
        })
      );
    });

  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (globalThis as typeof globalThis & { __flyRequests?: unknown[] })
            .__flyRequests?.[0]
      )
    )
    .toMatchObject({
      body: {
        intent: 'drop',
        payload: {
          target_component_id: 'vertical-target',
          position: 'after'
        }
      }
    });

  await page.evaluate(() => {
    (
      globalThis as typeof globalThis & { __resolveFlyFetch?: () => void }
    ).__resolveFlyFetch?.();
  });
});

test('keyboard-started DnD suppresses late drag samples and duplicate drops', async ({
  page
}) => {
  await mountRuntime(
    page,
    `
      <section
        id="drop-target"
        data-fly-component-id="drop-target"
        data-fly-index="0"
        style="margin:20px;width:240px;height:120px"
      >Drop target</section>
    `
  );
  await installDeferredFetch(page);

  const root = page.locator('#fly-root');
  const trigger = page.getByRole('button', { name: 'Begin hero drag' });
  await trigger.focus();
  await page.keyboard.press('Enter');
  await expect(trigger).toBeFocused();
  await expect(root).toHaveAttribute('data-fly-dragging', 'block');

  const startingSequence = await page.evaluate(() =>
    Math.max(
      0,
      ...(
        (
          globalThis as typeof globalThis & {
            __flyRuntimeEvents?: RuntimeEvent[];
          }
        ).__flyRuntimeEvents ?? []
      ).map((event) => event.sequence ?? 0)
    )
  );

  const frame = page.frameLocator('#canvas-a-frame');
  await frame.locator('#drop-target').evaluate((element) => {
    const rect = element.getBoundingClientRect();
    const common = {
      bubbles: true,
      clientX: rect.left + rect.width / 2,
      clientY: rect.top + rect.height / 2,
      pointerId: 1,
      pointerType: 'mouse',
      isPrimary: true
    };
    element.dispatchEvent(
      new PointerEvent('pointermove', { ...common, buttons: 1 })
    );
    element.dispatchEvent(
      new PointerEvent('pointerup', { ...common, buttons: 0 })
    );
    element.dispatchEvent(
      new PointerEvent('pointerup', { ...common, buttons: 0 })
    );
  });
  await frame
    .locator('body')
    .evaluate(
      () =>
        new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
        )
    );

  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (globalThis as typeof globalThis & { __flyRequests?: unknown[] })
            .__flyRequests?.length ?? 0
      )
    )
    .toBe(1);

  const state = await page.evaluate((startingSequence) => {
    const scope = globalThis as typeof globalThis & {
      __flyRuntimeEvents?: RuntimeEvent[];
      __flyRequests?: unknown[];
    };
    const messages = (scope.__flyRuntimeEvents ?? []).filter(
      (event) =>
        event.type === 'fly:canvas-message' &&
        (event.sequence ?? 0) > startingSequence
    );
    return {
      messageTypes: messages.map((event) => event.messageType),
      requests: scope.__flyRequests ?? [],
      dragging: document
        .querySelector('#fly-root')
        ?.getAttribute('data-fly-dragging'),
      overlaysHidden: Array.from(
        document.querySelectorAll('[data-fly-browser-overlay]')
      ).every((overlay) => overlay.getAttribute('aria-hidden') === 'true')
    };
  }, startingSequence);

  expect(
    state.messageTypes.filter((type) => type === 'drop_requested')
  ).toHaveLength(2);
  expect(state.messageTypes).not.toContain('drag_moved');
  expect(state.requests).toHaveLength(1);
  expect(state.requests[0]).toMatchObject({
    input: '/fly-intent',
    method: 'POST',
    body: {
      intent: 'drop',
      payload: {
        source: { kind: 'block', block_id: 'hero-block' },
        target_component_id: 'drop-target',
        position: 'inside'
      }
    }
  });
  expect(state.dragging).toBeNull();
  expect(state.overlaysHidden).toBe(true);
  await expect(
    page.locator('[data-fly-browser-overlay="insertion"]')
  ).toHaveCSS('display', 'none');

  await page.evaluate(() => {
    (
      globalThis as typeof globalThis & { __resolveFlyFetch?: () => void }
    ).__resolveFlyFetch?.();
  });
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (
            globalThis as typeof globalThis & {
              __flyRuntimeEvents?: RuntimeEvent[];
            }
          ).__flyRuntimeEvents?.filter(
            (event) => event.type === 'fly:browser-intent-response'
          ).length ?? 0
      )
    )
    .toBe(1);
});

test('geometry snapshots fail closed when the canvas resource limit is exceeded', async ({
  page
}) => {
  await mountRuntime(
    page,
    `
      <div data-fly-component-id="one"></div>
      <div data-fly-component-id="two"></div>
      <div data-fly-component-id="three"></div>
    `,
    { maxGeometryComponents: 2 }
  );

  const limited = await page.evaluate(() =>
    (
      globalThis as typeof globalThis & {
        __flyRuntimeEvents?: RuntimeEvent[];
      }
    ).__flyRuntimeEvents?.find(
      (event) =>
        event.messageType === 'geometry_snapshot' &&
        Boolean(event.message?.resource_limit)
    )
  );

  expect(limited?.message).toMatchObject({
    components: [],
    resource_limit: {
      kind: 'geometry_components',
      limit: 2,
      observed: 3
    }
  });

  await page.evaluate(() => {
    const root = document.querySelector('#fly-root');
    if (!(root instanceof HTMLElement)) throw new Error('Fly root unavailable');
    root.dispatchEvent(
      new CustomEvent('fly:select', {
        bubbles: true,
        detail: { componentId: 'one' }
      })
    );
  });
  await expect(page.locator('[data-fly-browser-overlay="selected"]')).toHaveCSS(
    'display',
    'none'
  );
});

test('a geometry limit cancels the drag and recovery does not resume it', async ({
  page
}) => {
  await mountRuntime(
    page,
    '<div id="target" data-fly-component-id="target" style="width:160px;height:120px"></div>',
    { maxGeometryComponents: 1 }
  );
  await installDeferredFetch(page);
  const root = page.locator('#fly-root');
  const begin = page.locator('#begin-drag');
  const target = page.frameLocator('#canvas-a-frame').locator('#target');
  const resourceStatus = root.locator(
    '[data-fly-browser-status="resource-limit"]'
  );
  await begin.click();
  await expect(root).toHaveAttribute('data-fly-dragging', 'block');

  await target.evaluate((element) => {
    const doc = element.ownerDocument;
    const extra = doc.createElement('div');
    extra.dataset.flyComponentId = 'over-limit';
    doc.body.append(extra);
    doc.defaultView?.dispatchEvent(new Event('resize'));
  });
  await expect(root).toHaveAttribute(
    'data-fly-resource-limited',
    'geometry_components'
  );
  await expect(resourceStatus).toContainText('geometry_components');
  await expect(root).not.toHaveAttribute('data-fly-dragging', 'block');

  await begin.click();
  await expect(root).not.toHaveAttribute('data-fly-dragging', 'block');
  await target.evaluate((element) => {
    const doc = element.ownerDocument;
    doc.querySelector('[data-fly-component-id="over-limit"]')?.remove();
    doc.defaultView?.dispatchEvent(new Event('resize'));
  });
  await expect(root).not.toHaveAttribute(
    'data-fly-resource-limited',
    'geometry_components'
  );
  await expect(resourceStatus).toHaveCount(0);

  await target.dispatchEvent('pointerup', {
    clientX: 20,
    clientY: 20,
    pointerType: 'mouse',
    isPrimary: true
  });
  await target.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => resolve(null)))
  );
  const requests = await page.evaluate(
    () =>
      (globalThis as typeof globalThis & { __flyRequests?: unknown[] })
        .__flyRequests ?? []
  );
  expect(requests).toEqual([]);

  await begin.click();
  await expect(root).toHaveAttribute('data-fly-dragging', 'block');
});
