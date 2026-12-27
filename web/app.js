'use strict';

(() => {
  const tg = window.Telegram?.WebApp;
  const byId = id => document.getElementById(id);
  const stage = byId('stage');
  const content = byId('content');
  const actions = byId('actions');
  const session = new URL(location.href).searchParams.get('s');
  const initial = { session, initData: tg?.initData || '' };
  let view, deadline, timer, choice, submitting = false, finished = false;
  const providers = {
    turnstile: ['https://challenges.cloudflare.com/turnstile/v0/api.js', 'turnstile'],
    hcaptcha: ['https://js.hcaptcha.com/1/api.js', 'hcaptcha'],
    recaptcha: ['https://www.google.com/recaptcha/api.js', 'grecaptcha'],
  };

  function theme() {
    const dark = tg?.colorScheme ? tg.colorScheme === 'dark' : matchMedia('(prefers-color-scheme: dark)').matches;
    document.documentElement.classList.toggle('dark', dark);
  }
  theme();
  tg?.onEvent('themeChanged', theme);
  tg?.ready();
  tg?.expand();

  function element(kind, label, css) {
    const node = document.createElement(kind);
    if (label) node.textContent = label;
    if (css) node.className = css;
    return node;
  }

  function button(label, click, css = 'primary', parent = actions) {
    const node = element('button', label, css);
    node.type = 'button';
    node.addEventListener('click', click);
    parent.append(node);
    return node;
  }

  function screen(title, step = '') {
    byId('title').textContent = title;
    byId('step').hidden = !step;
    byId('step').textContent = step;
    byId('error').hidden = true;
    content.replaceChildren();
    actions.replaceChildren();
    byId('title').focus({preventScroll: true});
    window.scrollTo(0, 0);
  }

  function error(message) {
    byId('error').textContent = message;
    byId('error').hidden = false;
  }

  function end(passed, title, detail) {
    if (finished) return;
    finished = true;
    clearInterval(timer);
    byId('clock').hidden = true;
    stage.classList.add('complete');
    stage.dataset.status = passed ? 'ok' : 'fail';
    screen(title);
    content.append(element('p', detail, 'result'));
    if (initial.initData) button('Закрыть', () => tg.close());
    if (tg?.isVersionAtLeast?.('6.1')) tg.HapticFeedback.notificationOccurred(passed ? 'success' : 'warning');
  }

  async function request(path, data) {
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 20000);
    try {
      const res = await fetch('./api/' + path, {
        method: 'POST', headers: {'Content-Type': 'application/json'}, signal: controller.signal,
        credentials: 'omit', cache: 'no-store', body: JSON.stringify({...initial, ...data}),
      });
      const result = await res.json();
      if (!res.ok) {
        const exception = new Error(result.error || 'Повторите попытку.');
        exception.final = res.status === 410 || res.status === 401;
        throw exception;
      }
      return result;
    } finally {
      clearTimeout(timeout);
    }
  }

  function tick() {
    const seconds = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
    byId('clock').classList.toggle('hurry', seconds <= 15);
    byId('remaining').textContent = Math.floor(seconds / 60) + ':' + String(seconds % 60).padStart(2, '0');
    byId('progress').setAttribute('stroke-dashoffset', String(100 - 100 * seconds / view.seconds));
    if (!seconds && !submitting) end(false, 'Время вышло', 'Закройте проверку и вернитесь в Telegram.');
  }

  async function send(answer) {
    if (finished || submitting) return;
    submitting = true;
    byId('error').hidden = true;
    document.querySelectorAll('button').forEach(b => b.disabled = true);
    const pending = element('p', 'Проверяем ответ…', 'result');
    pending.setAttribute('role', 'status');
    content.append(pending);
    try {
      const response = await request('submit', {answer: {rules: true, ...answer}});
      end(response.passed, response.passed ? 'Готово' : 'Проверка не пройдена', response.message);
    } catch (e) {
      if (e.final) return end(false, 'Проверка недоступна', e.message);
      pending.remove();
      document.querySelectorAll('button').forEach(b => b.disabled = false);
      error(e.final === false ? e.message : 'Нет связи с сервером. Проверьте подключение и попробуйте снова.');
      if (answer.token) {
        actions.replaceChildren();
        button('Повторить проверку', () => location.reload());
      }
    } finally { submitting = false; }
  }

  function rules() {
    const onlyRules = view.mode === 'rules';
    screen('Правила группы', onlyRules ? '' : 'Шаг 1 из 2');
    content.append(element('p', view.rules, 'rules'));
    if (Array.isArray(view.ruleLinks)) {
      for (const link of view.ruleLinks) {
        let url;
        try { url = new URL(link.url); } catch { continue; }
        if (url.protocol !== 'https:' || url.username || url.password || !link.text) continue;
        const a = element('a', link.text, 'rule-link');
        a.href = url.href;
        a.target = '_blank';
        a.rel = 'noopener noreferrer';
        a.append(element('small', url.hostname + ' ↗'));
        content.append(a);
      }
    }
    button(onlyRules ? 'Принимаю правила' : 'Принимаю и продолжаю', () => onlyRules ? send({}) : task());
    button('Не принимаю', () => {
      screen('Отказаться от правил?');
      const explanation = view.trial
        ? 'Пробная проверка закончится. Права участников и реальные заявки останутся без изменений.'
        : 'Проверка закончится. В зависимости от настроек группы заявку могут отклонить, а повторный вход — запретить.';
      content.append(element('p', explanation, 'result'));
      button('Вернуться к правилам', rules);
      button('Отказаться', () => send({rules:false}), 'danger');
    }, 'secondary');
  }

  function provider(task) {
    const [src, backend] = providers[task.mode];
    const host = element('div');
    host.id = 'widget';
    content.append(host);
    let loaded = false;
    const retry = () => {
      if (submitting || finished) return;
      error('Не удалось завершить проверку. Попробуйте ещё раз.');
      actions.replaceChildren();
      button('Повторить проверку', () => location.reload());
    };
    window.onGuardReady = () => {
      if (finished || loaded) return;
      loaded = true;
      const other = task.mode === 'turnstile' ? { action: 'join', cData: session } : {};
      try {
        window[backend].render(host, {
          sitekey: task.siteKey, theme: tg.colorScheme === 'dark' ? 'dark' : 'light',
          size: innerWidth < 338 ? 'compact' : 'normal',
          callback: token => send({token}), 'expired-callback': retry, 'error-callback': retry, ...other,
        });
      } catch { retry(); }
    };
    const tag = document.createElement('script');
    tag.src = src + '?onload=onGuardReady&render=explicit';
    tag.onerror = retry;
    document.head.append(tag);
    setTimeout(() => { if (!loaded) retry(); }, 12000);
  }

  function task() {
    const isProvider = Object.hasOwn(providers, view.mode);
    const title = {math:'Решите пример', quiz:'Ответьте на вопрос', images:'Найдите пару'}[view.mode] || 'Проверка участника';
    screen(title, view.rules ? 'Шаг 2 из 2' : '');
    if (isProvider) {
      content.append(element('p', 'Пройдите проверку, чтобы продолжить.', 'result'));
      return provider(view);
    }
    if (!view.choices?.length) {
      content.append(element('p', 'Подтвердите, что хотите вступить в группу.'));
      button('Подтвердить заявку', () => send({confirm:true}));
      return;
    }
    content.append(element('p', view.question, view.mode === 'math' ? 'math' : 'task'));
    if (view.image?.startsWith('data:image/png;base64,')) {
      const picture = element('img');
      picture.alt = 'Изображение для проверки';
      picture.src = view.image;
      content.append(picture);
    }
    const choices = element('div', null, 'choices');
    if (view.choices.some(answer => [...answer].length > 12)) choices.classList.add('long');
    choices.setAttribute('role', 'group');
    choices.setAttribute('aria-label', 'Варианты ответа');
    content.append(choices);
    const submit = button('Подтвердить ответ', () => send({choice}));
    submit.disabled = true;
    view.choices.forEach((answer, index) => {
      const symbol = /\p{Extended_Pictographic}/u.test(answer) && [...answer].length < 6;
      const control = button(answer, () => {
        choice = index;
        submit.disabled = false;
        choices.querySelectorAll('button').forEach(b => b.setAttribute('aria-pressed', String(b === control)));
        if (tg?.isVersionAtLeast?.('6.1')) tg.HapticFeedback.selectionChanged();
      }, symbol ? 'symbol' : '', choices);
      control.setAttribute('aria-pressed', 'false');
    });
  }

  async function start() {
    if (!session || !initial.initData) return end(false, 'Откройте Telegram', 'Вернитесь к заявке или нажмите кнопку проверки в сообщении бота.');
    screen('Загружаем проверку…');
    try {
      view = await request('check');
      byId('group').textContent = view.group || 'Telegram';
      if (view.trial) byId('context').textContent = 'Пробная проверка';
      deadline = Date.now() + view.seconds * 1000;
      byId('clock').hidden = false;
      timer = setInterval(tick, 500);
      tick();
      if (!finished) view.rules ? rules() : task();
    } catch (e) {
      if (e.final) return end(false, 'Проверка недоступна', e.message);
      screen('Не удалось загрузить проверку');
      error('Проверьте подключение и повторите попытку.');
      button('Повторить', start);
    }
  }
  start();
})();
