// Accessible form validation action synchronizing `:user-invalid` with `aria-invalid`,
// dynamic `aria-describedby` error links, and a shared polite live-region announcer.

let liveAnnouncer: HTMLDivElement | null = null;
let announceTimer: ReturnType<typeof setTimeout> | undefined;
let announcedField: Element | null = null;

function getAnnouncer(): HTMLDivElement | null {
  if (typeof document === 'undefined') return null;
  if (!liveAnnouncer || !document.body.contains(liveAnnouncer)) {
    liveAnnouncer = document.createElement('div');
    liveAnnouncer.setAttribute('aria-live', 'polite');
    liveAnnouncer.classList.add('visually-hidden');
    document.body.append(liveAnnouncer);
  }
  return liveAnnouncer;
}

function linkError(el: HTMLElement, shown: boolean) {
  const errorId = el.dataset.error;
  if (!errorId) return;
  const ids = (el.getAttribute('aria-describedby') || '')
    .split(/\s+/)
    .filter((id) => id && id !== errorId);
  if (shown) ids.push(errorId);
  if (ids.length) el.setAttribute('aria-describedby', ids.join(' '));
  else el.removeAttribute('aria-describedby');
}

function spokenText(node: HTMLElement): string {
  const copy = node.cloneNode(true) as HTMLElement;
  copy.querySelectorAll('[aria-hidden="true"]').forEach((n) => n.remove());
  copy.querySelectorAll('[role="img"][aria-label]').forEach((n) => {
    n.replaceWith(`${n.getAttribute('aria-label')}: `);
  });
  return (copy.textContent || '').replace(/\s+/g, ' ').trim();
}

function announceError(el: HTMLElement) {
  const errorId = el.dataset.error;
  if (!errorId) return;
  const errEl = document.getElementById(errorId);
  const announcer = getAnnouncer();
  if (!errEl || !announcer) return;

  const ctrl = el as HTMLInputElement;
  const label = ctrl.labels?.[0] ? `${spokenText(ctrl.labels[0])}: ` : '';
  clearTimeout(announceTimer);
  announcer.textContent = '';
  announcedField = el;
  announceTimer = setTimeout(() => {
    announcer.textContent = label + spokenText(errEl);
  }, 500);
}

export function formA11y(node: HTMLElement) {
  const flagged = new WeakSet<Element>();
  const announced = new WeakSet<Element>();

  const syncAria = (target: EventTarget | null, announce = false) => {
    if (!(target instanceof HTMLElement)) return;
    if (!target.matches('input, select, textarea')) return;

    let invalid = false;
    try {
      invalid = target.matches(':user-invalid');
    } catch {
      invalid = false;
    }

    if (invalid) {
      if (announce && !announced.has(target)) {
        announceError(target);
        announced.add(target);
      }
      target.setAttribute('aria-invalid', 'true');
      linkError(target, true);
      flagged.add(target);
    } else if (flagged.has(target) || target.getAttribute('aria-invalid') !== 'true') {
      target.setAttribute('aria-invalid', 'false');
      linkError(target, false);
      flagged.delete(target);
      announced.delete(target);
      if (announcedField === target && liveAnnouncer) {
        clearTimeout(announceTimer);
        liveAnnouncer.textContent = '';
      }
    }
  };

  const initFields = () => {
    node.querySelectorAll('input, select, textarea').forEach((el) => syncAria(el));
  };
  initFields();

  const onBlur = (e: FocusEvent) => syncAria(e.target, true);
  const onInput = (e: Event) => {
    if (e.target instanceof HTMLElement && e.target.hasAttribute('aria-invalid')) {
      syncAria(e.target);
    }
  };
  const onChange = (e: Event) => syncAria(e.target, true);
  const onInvalid = (e: Event) => {
    if (e.target instanceof Element) {
      announced.add(e.target);
      syncAria(e.target);
    }
  };
  const onReset = () => {
    setTimeout(() => initFields());
  };

  node.addEventListener('blur', onBlur, true);
  node.addEventListener('input', onInput);
  node.addEventListener('change', onChange, true);
  node.addEventListener('invalid', onInvalid, true);
  node.addEventListener('reset', onReset, true);

  return {
    update() {
      initFields();
    },
    destroy() {
      node.removeEventListener('blur', onBlur, true);
      node.removeEventListener('input', onInput);
      node.removeEventListener('change', onChange, true);
      node.removeEventListener('invalid', onInvalid, true);
      node.removeEventListener('reset', onReset, true);
    },
  };
}
