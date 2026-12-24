import { expect, Page, test } from '@playwright/test';
import { readFile } from 'node:fs/promises';
import { resolve } from 'node:path';

// Browser side of the classic-SSR control contract of the Fly editor.
//
// A server-rendered Page Builder has no Leptos event handlers: the palette and the layer tree
// work only because `fly-browser.js` binds the `data-fly-*` attributes that `fly-leptos` renders
// (`FlyPalette`, `FlyLayerTree` in `crates/ui/fly/leptos/src/editor.rs`) and that the Page
// Builder toolbar renders (`AuthoringToolbar`, viewport select). The markup below has the shape
// those components emit; their render tests pin that shape, this file pins what the adapter does
// with it, and `scripts/verify/verify-fly-ssr-control-contract.mjs` keeps the three in step.

const adapterPath = resolve(
  process.cwd(),
  '../../crates/ui/fly/browser/assets/fly-browser.js'
);

type RecordedRequest = {
  input: string;
  method: string;
  body: {
    intent?: string;
    page_id?: string;
    revision?: string;
    payload?: Record<string, unknown>;
  } | null;
};

type AdapterState = {
  selectedId: string | null;
  activeDrag: Record<string, unknown> | null;
  dragging: string | null;
};

type FlyGlobal = typeof globalThis & {
  FlyBrowser?: {
    mount?: (root: Element) => {
      selectedId?: string | null;
      activeDrag?: Record<string, unknown> | null;
      postIntents?: boolean;
      emitIntent?: (
        intent: string,
        payload: Record<string, unknown>
      ) => Promise<unknown>;
    } | null;
  };
  __flyRequests?: RecordedRequest[];
  __flySelections?: unknown[];
};

async function mountSsrControls(page: Page) {
  const adapterSource = await readFile(adapterPath, 'utf8');
  await page.setContent(`
    <div
      id="fly-root"
      data-fly-browser-root
      data-fly-page-id="home"
      data-fly-revision="rev-1"
      data-fly-project-hash="hash-1"
      data-fly-expected-origin="null"
      data-fly-intent-endpoint="/fly-intent"
      style="position:relative"
    >
      <label>
        <span>Device</span>
        <select
          id="viewport"
          data-fly-action="set-viewport"
          data-fly-route-query="fly_viewport"
        >
          <option value="" selected>Custom 1280 × 720</option>
          <option value="desktop-wide">Desktop 1440</option>
          <option value="tablet">Tablet 768</option>
        </select>
      </label>
      <div class="fly-palette" role="group" aria-label="Blocks">
        <details class="fly-palette__category" open>
          <summary>forum</summary>
          <div role="list">
            <div
              id="allowed-item"
              class="fly-palette__item"
              role="listitem"
              data-fly-block-id="forum.topic_list"
              data-fly-category="forum"
              data-fly-contribution-ids="forum.widgets"
              data-fly-can-insert="true"
              data-fly-can-drag="true"
            >
              <button
                id="allowed-insert"
                type="button"
                class="fly-palette__block"
                aria-label="Add: Topic list"
                data-fly-action="insert-block"
              >Topic list</button>
              <button
                id="allowed-drag"
                type="button"
                class="fly-palette__drag"
                aria-label="Drag: Topic list"
                data-fly-action="begin-block-drag"
              >Drag</button>
            </div>
            <div
              id="denied-item"
              class="fly-palette__item"
              role="listitem"
              data-fly-block-id="forum.category_list"
              data-fly-category="forum"
              data-fly-contribution-ids="forum.widgets"
              data-fly-can-insert="false"
              data-fly-can-drag="false"
            >
              <button
                id="denied-insert"
                type="button"
                class="fly-palette__block"
                aria-label="Add: Category list"
                data-fly-action="insert-block"
                disabled
              >Category list</button>
              <button
                id="denied-drag"
                type="button"
                class="fly-palette__drag"
                aria-label="Drag: Category list"
                data-fly-action="begin-block-drag"
                disabled
              >Drag</button>
            </div>
          </div>
        </details>
      </div>
      <ol
        class="fly-layers"
        aria-label="Layers"
        data-fly-wasm-hydrated="true"
      >
        <li>
          <button
            id="layer-hero"
            type="button"
            class="fly-layers__row pl-2"
            data-fly-component-id="hero-title"
            data-fly-action="select-component"
          >h1 · hero-title</button>
        </li>
        <li>
          <button id="layer-opaque" type="button" class="fly-layers__row pl-2" disabled>
            Opaque component (preserved)
          </button>
        </li>
      </ol>
      <iframe
        id="canvas-a-frame"
        data-fly-iframe-canvas
        srcdoc="<!doctype html><html><body>canvas</body></html>"
      ></iframe>
    </div>
  `);

  await page.evaluate(async (source) => {
    const root = document.querySelector('#fly-root');
    if (!(root instanceof HTMLElement)) throw new Error('Fly root unavailable');

    const fly = globalThis as FlyGlobal;
    const requests: RecordedRequest[] = [];
    fly.__flyRequests = requests;
    globalThis.fetch = async (input, init = {}) => {
      const body = typeof init.body === 'string' ? JSON.parse(init.body) : null;
      requests.push({
        input: String(input),
        method: init.method ?? 'GET',
        body
      });
      // `reload: false` keeps the page: a real endpoint answers a mutating intent with
      // `reload: true`, which would discard the state this test reads back.
      const state: Record<string, unknown> = {
        revision_id: 'rev-2',
        project_hash: 'hash-2'
      };
      if (body?.intent === 'activate_page') state.selected_component_id = null;
      return new Response(
        JSON.stringify({
          result: state,
          reload: false,
          draft_token: 'draft-1',
          draft_generation: 1
        }),
        { status: 200, headers: { 'content-type': 'application/json' } }
      );
    };

    const selections: unknown[] = [];
    fly.__flySelections = selections;
    root.addEventListener('fly:select', (event) => {
      selections.push((event as CustomEvent).detail);
    });

    const url = URL.createObjectURL(
      new Blob([source], { type: 'text/javascript' })
    );
    try {
      await import(url);
    } finally {
      URL.revokeObjectURL(url);
    }
  }, adapterSource);

  await expect(page.locator('#fly-root')).toHaveAttribute(
    'data-fly-browser-mounted',
    'true'
  );
}

async function requests(page: Page): Promise<RecordedRequest[]> {
  return page.evaluate(() => (globalThis as FlyGlobal).__flyRequests ?? []);
}

async function adapterState(page: Page): Promise<AdapterState> {
  return page.evaluate(() => {
    const root = document.querySelector('#fly-root');
    if (!(root instanceof HTMLElement)) throw new Error('Fly root unavailable');
    const adapter = (globalThis as FlyGlobal).FlyBrowser?.mount?.(root);
    if (!adapter) throw new Error('Fly browser adapter unavailable');
    return {
      selectedId: adapter.selectedId ?? null,
      activeDrag: adapter.activeDrag ?? null,
      dragging: root.dataset.flyDragging ?? null
    };
  });
}

test('the palette insert control posts insert_block for its block', async ({
  page
}) => {
  await mountSsrControls(page);

  await page.locator('#allowed-insert').click();

  await expect.poll(async () => (await requests(page)).length).toBe(1);
  const [request] = await requests(page);
  expect(request.input).toContain('/fly-intent');
  expect(request.method).toBe('POST');
  expect(request.body).toMatchObject({
    intent: 'insert_block',
    page_id: 'home',
    revision: 'rev-1',
    payload: { block_id: 'forum.topic_list' }
  });
});

test('a disabled insert control posts nothing', async ({ page }) => {
  await mountSsrControls(page);

  await page.evaluate(() => {
    const button = document.querySelector('#denied-insert');
    if (!(button instanceof HTMLButtonElement))
      throw new Error('insert control unavailable');
    button.click();
  });
  // A click that did reach the adapter would post within the same task.
  await page.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => resolve(null)))
  );

  expect(await requests(page)).toEqual([]);
});

test('the palette drag control arms a block drag without a request', async ({
  page
}) => {
  await mountSsrControls(page);

  await page.locator('#allowed-drag').focus();
  await page.keyboard.press('Enter');

  expect(await adapterState(page)).toMatchObject({
    activeDrag: { kind: 'block', block_id: 'forum.topic_list' },
    dragging: 'block'
  });
  expect(await requests(page)).toEqual([]);
});

test('only a palette item that may be dragged becomes a drag source', async ({
  page
}) => {
  await mountSsrControls(page);

  await expect(page.locator('#allowed-item')).toHaveAttribute(
    'draggable',
    'true'
  );
  await expect(page.locator('#denied-item')).not.toHaveAttribute('draggable');

  const dragStart = (selector: string) =>
    page.evaluate((target) => {
      const item = document.querySelector(target);
      if (!(item instanceof HTMLElement))
        throw new Error('palette item unavailable');
      item.dispatchEvent(
        new DragEvent('dragstart', {
          bubbles: true,
          dataTransfer: new DataTransfer()
        })
      );
    }, selector);

  await dragStart('#denied-item');
  expect(await adapterState(page)).toMatchObject({
    activeDrag: null,
    dragging: null
  });

  await dragStart('#allowed-item');
  expect(await adapterState(page)).toMatchObject({
    activeDrag: { kind: 'block', block_id: 'forum.topic_list' },
    dragging: 'block'
  });
});

test('a layer row selects its component and later intents carry the selection', async ({
  page
}) => {
  await mountSsrControls(page);

  await page.locator('#layer-hero').click();

  expect(await adapterState(page)).toMatchObject({ selectedId: 'hero-title' });
  expect(
    await page.evaluate(() => (globalThis as FlyGlobal).__flySelections ?? [])
  ).toEqual([{ componentId: 'hero-title', source: 'ssr-control' }]);
  // Selecting is local: the server learns the selection from the next intent.
  expect(await requests(page)).toEqual([]);

  await page.locator('#allowed-insert').click();
  await expect.poll(async () => (await requests(page)).length).toBe(1);
  const [request] = await requests(page);
  expect(request.body?.payload).toMatchObject({
    block_id: 'forum.topic_list',
    selected_component_id: 'hero-title'
  });
});

test('server page activation clears the previous selection before the next mutation', async ({
  page
}) => {
  await mountSsrControls(page);
  await page.locator('#layer-hero').click();
  expect(await adapterState(page)).toMatchObject({ selectedId: 'hero-title' });

  await page.evaluate(async () => {
    const root = document.querySelector('#fly-root');
    if (!(root instanceof HTMLElement)) throw new Error('Fly root unavailable');
    const adapter = (globalThis as FlyGlobal).FlyBrowser?.mount?.(root);
    if (!adapter?.emitIntent)
      throw new Error('Fly browser intent transport unavailable');
    await adapter.emitIntent('activate_page', {
      page_index: 1,
      page_id: 'about'
    });
  });

  await expect
    .poll(async () => (await adapterState(page)).selectedId)
    .toBeNull();
  const activation = (await requests(page))[0];
  expect(activation.body?.payload).toMatchObject({
    page_index: 1,
    page_id: 'about'
  });
  expect(activation.body?.payload).not.toHaveProperty('selected_component_id');

  await page.evaluate(async () => {
    const root = document.querySelector('#fly-root');
    if (!(root instanceof HTMLElement)) throw new Error('Fly root unavailable');
    const adapter = (globalThis as FlyGlobal).FlyBrowser?.mount?.(root);
    if (!adapter?.emitIntent)
      throw new Error('Fly browser intent transport unavailable');
    await adapter.emitIntent('insert_block', { block_id: 'forum.topic_list' });
  });

  await expect.poll(async () => (await requests(page)).length).toBe(2);
  expect((await requests(page))[1].body?.payload).not.toHaveProperty(
    'selected_component_id'
  );
});

test('selection and focus intents discard a stale selection hint', async ({
  page
}) => {
  await mountSsrControls(page);
  await page.locator('#layer-hero').click();

  await page.evaluate(async () => {
    const root = document.querySelector('#fly-root');
    if (!(root instanceof HTMLElement)) throw new Error('Fly root unavailable');
    const adapter = (globalThis as FlyGlobal).FlyBrowser?.mount?.(root);
    if (!adapter?.emitIntent)
      throw new Error('Fly browser intent transport unavailable');
    for (const intent of ['select', 'focus_requested']) {
      await adapter.emitIntent(intent, {
        component_id: 'hero-title',
        selected_component_id: 'stale-component'
      });
    }
  });

  const recorded = await requests(page);
  expect(recorded.map(request => request.body?.intent)).toEqual([
    'select',
    'focus_requested'
  ]);
  for (const request of recorded) {
    expect(request.body?.payload).toMatchObject({ component_id: 'hero-title' });
    expect(request.body?.payload).not.toHaveProperty('selected_component_id');
  }
});

test('nested canvas controls select and drag only the nearest component', async ({
  page
}) => {
  await mountSsrControls(page);
  await page.evaluate(() => {
    const root = document.querySelector('#fly-root');
    if (!(root instanceof HTMLElement)) throw new Error('Fly root unavailable');
    const canvas = document.createElement('div');
    canvas.dataset.flyCanvas = 'true';
    canvas.innerHTML = '<div data-fly-component-id="outer"><button id="inner-canvas-control" data-fly-component-id="inner">Nested button</button></div>';
    root.append(canvas);
  });

  await page.locator('#inner-canvas-control').click();
  expect(await adapterState(page)).toMatchObject({ selectedId: 'inner' });
  expect(await selections(page)).toEqual([
    { componentId: 'inner', source: 'ssr-control' }
  ]);

  await page.locator('#inner-canvas-control').dispatchEvent('dragstart');
  expect(await adapterState(page)).toMatchObject({
    selectedId: 'inner',
    activeDrag: { kind: 'component', component_id: 'inner' }
  });
  expect(await selections(page)).toHaveLength(1);
  await page.locator('#inner-canvas-control').dispatchEvent('dragend');
  expect(await adapterState(page)).toMatchObject({ activeDrag: null });
});

async function selections(page: Page): Promise<unknown[]> {
  return page.evaluate(() => (globalThis as FlyGlobal).__flySelections ?? []);
}

// The host bootstrap retargets the server-rendered forms on `fly:select`. A selection that
// changes without the event leaves those forms on the previous component, so each cause of a
// change is pinned here, not only the click on a row that existed at mount.
test('a row added after the mount selects its component and announces it', async ({
  page
}) => {
  await mountSsrControls(page);

  await page.evaluate(() => {
    const row = document.createElement('button');
    row.id = 'layer-late';
    row.type = 'button';
    row.textContent = 'Late row';
    row.dataset.flyAction = 'select-component';
    row.dataset.flyComponentId = 'late-component';
    document.querySelector('#fly-root')?.append(row);
  });
  await page.locator('#layer-late').click();

  expect(await adapterState(page)).toMatchObject({
    selectedId: 'late-component'
  });
  expect(await selections(page)).toEqual([
    { componentId: 'late-component', source: 'ssr-control' }
  ]);
});

test('dragging a hydrated layer row announces selection without claiming classic drag ownership', async ({
  page
}) => {
  await mountSsrControls(page);

  await page.locator('#layer-hero').dispatchEvent('dragstart');

  expect(await adapterState(page)).toMatchObject({
    selectedId: 'hero-title',
    dragging: null
  });
  expect(await selections(page)).toEqual([
    { componentId: 'hero-title', source: 'ssr-control' }
  ]);
});

test('selecting the selected component again announces nothing', async ({
  page
}) => {
  await mountSsrControls(page);

  await page.locator('#layer-hero').click();
  await page.locator('#layer-hero').click();
  await page.locator('#layer-hero').dispatchEvent('dragstart');

  expect(await selections(page)).toEqual([
    { componentId: 'hero-title', source: 'ssr-control' }
  ]);
});

test('hydrated palette and layer islands defer to Dioxus while canvas selection remains classic-JS-owned', async ({
  page
}) => {
  await mountSsrControls(page);

  await page.evaluate(() => {
    const root = document.querySelector('#fly-root');
    if (!(root instanceof HTMLElement)) throw new Error('Fly root unavailable');
    const adapter = (globalThis as FlyGlobal).FlyBrowser?.mount?.(root);
    if (!adapter?.emitIntent)
      throw new Error('Fly browser intent transport unavailable');
    adapter.postIntents = true;

    root
      .querySelector('.fly-palette')
      ?.setAttribute('data-fly-wasm-hydrated', 'true');
    root
      .querySelector('.fly-layers')
      ?.setAttribute('data-fly-wasm-hydrated', 'true');

    const insert = root.querySelector('#allowed-insert');
    insert?.addEventListener('click', () => {
      void adapter.emitIntent?.('insert_block', {
        block_id: 'forum.topic_list'
      });
    });
    root.querySelector('#allowed-drag')?.setAttribute('draggable', 'true');

    const canvas = document.createElement('div');
    canvas.dataset.flyCanvas = 'true';
    const component = document.createElement('button');
    component.id = 'canvas-component';
    component.dataset.flyComponentId = 'canvas-hero';
    component.textContent = 'Canvas hero';
    canvas.append(component);
    root.append(canvas);
  });

  await page.locator('#allowed-insert').click();
  await expect.poll(async () => (await requests(page)).length).toBe(1);

  await page.locator('#layer-hero').click();
  await page.locator('#layer-hero').dispatchEvent('dragstart');
  await page.locator('#allowed-drag').dispatchEvent('dragstart');
  expect(await adapterState(page)).toMatchObject({
    selectedId: 'hero-title',
    activeDrag: null,
    dragging: null
  });
  expect(await requests(page)).toHaveLength(1);

  await page.locator('#canvas-component').click();
  await expect.poll(async () => (await requests(page)).length).toBe(2);
  const recorded = await requests(page);
  expect(recorded[0].body).toMatchObject({
    intent: 'insert_block',
    payload: { block_id: 'forum.topic_list' }
  });
  expect(recorded[1].body).toMatchObject({
    intent: 'select',
    payload: { component_id: 'canvas-hero' }
  });
  expect(await selections(page)).toEqual([
    { componentId: 'hero-title', source: 'ssr-control' },
    { componentId: 'canvas-hero', source: 'ssr-control' }
  ]);
});

test('a row without a component id is not a selection or drag source', async ({
  page
}) => {
  await mountSsrControls(page);

  await expect(page.locator('#layer-hero')).toHaveAttribute(
    'draggable',
    'true'
  );
  await expect(page.locator('#layer-opaque')).not.toHaveAttribute('draggable');
  expect(await adapterState(page)).toMatchObject({ selectedId: null });
});

// The viewport switch is view state the server renders from the request, so the adapter writes
// the chosen preset into the route and navigates instead of posting an intent.
const editorOrigin = 'http://fly-editor.test';

async function openEditorRoute(page: Page, search: string) {
  await page.route(`${editorOrigin}/**`, (route) =>
    route.fulfill({
      contentType: 'text/html',
      body: '<!doctype html><html><body data-fly-navigated></body></html>'
    })
  );
  await page.goto(`${editorOrigin}/admin/pages/home${search}`);
  await mountSsrControls(page);
}

test('the viewport select writes the preset into the route and keeps the rest of it', async ({
  page
}) => {
  await openEditorRoute(page, '?fly_draft=draft-1&tab=builder');

  await page.locator('#viewport').selectOption('tablet');

  await page.waitForURL(
    (url) => url.searchParams.get('fly_viewport') === 'tablet'
  );
  const url = new URL(page.url());
  expect(url.origin + url.pathname).toBe(`${editorOrigin}/admin/pages/home`);
  expect(url.searchParams.get('fly_draft')).toBe('draft-1');
  expect(url.searchParams.get('tab')).toBe('builder');
  // The server answered the navigation: this is a new document, not the mounted one.
  await expect(page.locator('body')).toHaveAttribute('data-fly-navigated', '');
});

test('the viewport select replaces a preset that is already in the route', async ({
  page
}) => {
  await openEditorRoute(page, '?fly_viewport=tablet&fly_draft=draft-1');

  await page.locator('#viewport').selectOption('desktop-wide');

  await page.waitForURL(
    (url) => url.searchParams.get('fly_viewport') === 'desktop-wide'
  );
  const url = new URL(page.url());
  expect(url.searchParams.getAll('fly_viewport')).toEqual(['desktop-wide']);
  expect(url.searchParams.get('fly_draft')).toBe('draft-1');
});

test('the viewport select does not navigate for the preset in effect', async ({
  page
}) => {
  await openEditorRoute(page, '?fly_viewport=tablet');
  const before = page.url();

  await page.locator('#viewport').selectOption('tablet');

  // The choice does not change what the server would render, so the mounted page stays.
  await expect(page.locator('#fly-root')).toHaveAttribute(
    'data-fly-browser-mounted',
    'true'
  );
  expect(page.url()).toBe(before);
  expect(await requests(page)).toEqual([]);
});

test('the option without a preset removes the key and keeps the rest of the route', async ({
  page
}) => {
  await openEditorRoute(
    page,
    '?fly_draft=draft-1&fly_viewport=tablet&tab=builder'
  );

  await page.locator('#viewport').selectOption('');

  await page.waitForURL((url) => !url.searchParams.has('fly_viewport'));
  const url = new URL(page.url());
  expect(url.origin + url.pathname).toBe(`${editorOrigin}/admin/pages/home`);
  expect(url.searchParams.get('fly_draft')).toBe('draft-1');
  expect(url.searchParams.get('tab')).toBe('builder');
  // The server answered the navigation: this is a new document, not the mounted one.
  await expect(page.locator('body')).toHaveAttribute('data-fly-navigated', '');
});

test('the option without a preset does not navigate when the route names none', async ({
  page
}) => {
  await openEditorRoute(page, '?fly_draft=draft-1');
  const before = page.url();

  // The fixture renders the empty option selected; leave it and come back.
  await page.locator('#viewport').evaluate((select: HTMLSelectElement) => {
    select.value = 'tablet';
    select.value = '';
    select.dispatchEvent(new Event('change', { bubbles: true }));
  });

  await expect(page.locator('#fly-root')).toHaveAttribute(
    'data-fly-browser-mounted',
    'true'
  );
  expect(page.url()).toBe(before);
  expect(await requests(page)).toEqual([]);
});

test('the viewport select posts no intent', async ({ page }) => {
  await openEditorRoute(page, '');
  const posted: string[] = [];
  page.on('request', (request) => {
    if (request.method() === 'POST') posted.push(request.url());
  });

  await page.locator('#viewport').selectOption('tablet');
  await page.waitForURL(
    (url) => url.searchParams.get('fly_viewport') === 'tablet'
  );

  expect(posted).toEqual([]);
});
