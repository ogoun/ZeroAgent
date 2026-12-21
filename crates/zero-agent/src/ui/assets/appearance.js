// Run before application modules and the first paint. No network or cookies.
(() => {
  const root = document.documentElement;
  // Some mobile browsers pan the visual viewport over an unchanged layout
  // when the keyboard opens. Keep zoom and normal desktop sizing native.
  const view = window.visualViewport;
  if (view) {
    const fit = () => {
      const reduced = Math.abs(view.scale - 1) < 0.01 && view.height > 0 &&
        (view.height < innerHeight - 1 || view.offsetTop > 0);
      root.style.setProperty('--visual-h', reduced ? view.height + 'px' : '');
      root.style.setProperty('--visual-top', reduced ? view.offsetTop + 'px' : '');
    };
    view.addEventListener('resize', fit);
    view.addEventListener('scroll', fit);
    window.addEventListener('resize', fit);
    fit();
  }
  const scheme = matchMedia('(prefers-color-scheme: dark)');
  const key = 'zero.appearance.v1';
  const read = () => {
    try { return JSON.parse(localStorage.getItem(key)) || {}; }
    catch { return {}; }
  };
  const saved = read();
  const ru = saved.language === 'ru';
  let theme = ['light', 'dark'].includes(saved.theme) ? saved.theme : 'system';
  const apply = () => {
    root.dataset.theme = theme === 'system' ? (scheme.matches ? 'dark' : 'light') : theme;
  };
  root.lang = ru ? 'ru' : 'en';
  apply();
  scheme.addEventListener('change', apply);
  window.addEventListener('storage', event => {
    if (event.key === key || event.key === null) {
      const current = read();
      theme = ['light', 'dark'].includes(current.theme) ? current.theme : 'system';
      apply();
    }
  });

  function element(parent, tag, text) {
    const node = document.createElement(tag);
    if (text) node.textContent = text;
    parent.append(node);
    return node;
  }
  function select(parent, text, items, selected) {
    const label = element(parent, 'label', text);
    const select = element(label, 'select');
    for (const [value, name] of items) select.add(new Option(name, value));
    select.value = selected;
    return select;
  }
  const title = ru ? 'Язык и тема' : 'Language and theme';
  function open() {
    const modal = element(document.body, 'dialog');
    modal.className = 'zero-appearance';
    modal.setAttribute('aria-label', title);
    const form = element(modal, 'form');
    element(form, 'h2', title);
    const language = select(form, 'Language / Язык',
      [['en', 'English'], ['ru', 'Русский']], root.lang);
    const mode = select(form, ru ? 'Тема' : 'Theme', [
      ['system', ru ? 'Как в системе' : 'System'],
      ['light', ru ? 'Светлая' : 'Light'],
      ['dark', ru ? 'Тёмная' : 'Dark']
    ], theme);
    const note = element(form, 'p');
    note.setAttribute('role','status');
    language.onchange = () => {
      note.textContent = language.value === root.lang ? '' :
        (ru ? 'Страница перезагрузится. Сохраните изменения перед применением.'
            : 'The page will reload. Save your work before applying.');
    };
    mode.onchange = () => {
      root.dataset.theme = mode.value === 'system' ? (scheme.matches ? 'dark' : 'light') : mode.value;
    };
    const actions = element(form, 'div');
    const cancel = element(actions, 'button', ru ? 'Отмена' : 'Cancel');
    cancel.type = 'button';
    cancel.onclick = () => modal.close();
    element(actions, 'button', ru ? 'Применить' : 'Apply').type = 'submit';
    form.onsubmit = event => {
      event.preventDefault();
      try {
        localStorage.setItem(key, JSON.stringify({language: language.value, theme: mode.value}));
      } catch {
        note.textContent = ru ? 'Браузер запретил сохранение настроек.' : 'Browser storage is unavailable.';
        return;
      }
      theme = mode.value;
      apply();
      modal.close();
      if (language.value !== root.lang) {
        window.dispatchEvent(new Event('zero-before-language-reload'));
        location.reload();
      }
    };
    modal.onclose = () => { apply(); modal.remove(); };
    modal.onkeydown = event => event.stopPropagation();
    modal.showModal();
  }
  customElements.define('zero-appearance', class extends HTMLElement {
    connectedCallback() {
      if (this.firstChild) return;
      const button = element(this, 'button', ru ? 'РУ ◐' : 'EN ◐');
      button.type = 'button';
      button.title = title;
      button.setAttribute('aria-label', title);
      button.setAttribute('aria-haspopup', 'dialog');
      button.onclick = open;
    }
  });
})();
