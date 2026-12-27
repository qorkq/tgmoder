# Проверка перед вступлением

Мини-приложение входит в бинарный файл бота. Оно работает через отдельный HTTP-сервер на локальном адресе. Бот по-прежнему получает обновления через длительный опрос Telegram. Публичный webhook для этого не нужен.

## Публикация через HTTPS

1. Скопируйте [verification.env.example](verification.env.example) в `~/.config/tgmoder/verification.env` рядом с файлом токена. Ограничьте доступ командой `chmod 600 ~/.config/tgmoder/verification.env`. Пользовательская служба из [tgmoder.service](tgmoder.service) читает оба файла.
2. Укажите свободный локальный адрес в `TG_WEB_BIND`. Пока задан только этот параметр, Telegram не получает ссылок на приложение. Перезапустите бота и проверьте ответ `ok`.

   ```bash
   systemctl --user daemon-reload
   systemctl --user restart tgmoder.service
   curl -fsS http://127.0.0.1:8787/healthz
   ```

3. Выберите HTTPS-домен с действующим сертификатом. Добавьте [блок Nginx](nginx-admission.conf) в его секцию `server`. Сверьте порт и путь, проверьте конфигурацию перед перезагрузкой Nginx. Открывать порт 8787 в интернет не нужно.
4. Проверьте снаружи `https://example.org/admit/healthz` и `https://example.org/admit/`, подставив свой домен. Вне Telegram страница предложит вернуться в приложение. Это штатное поведение. Укажите в `TG_WEB_URL` полный адрес со схемой HTTPS и завершающим слэшем, например `https://example.org/admit/`. Перезапустите службу.
5. В настройках своего бота в [BotFather](https://t.me/BotFather) включите поддержку запросов на вступление. В настройках группы назначьте его ботом-стражем и дайте право приглашать участников. В группе откройте `/settings` и выберите «Бот-страж». Проверьте на отдельной заявке принятие правил и пример.

[Telegram отправляет боту запрос с query_id](https://core.telegram.org/bots/webapps#launching-mini-apps-on-chat-join-requests), когда он назначен стражем. Бот открывает мини-приложение вызовом [sendChatJoinRequestWebApp](https://core.telegram.org/bots/api#sendchatjoinrequestwebapp) и возвращает решение через [answerChatJoinRequestQuery](https://core.telegram.org/bots/api#answerchatjoinrequestquery). При недоступности приложения запрос остаётся в очереди. Без публичного адреса бот может отправить проверку в личный чат, если Telegram передал его временный идентификатор.

## Ключи провайдеров

Для проверки правил, примера, викторины и картинок аккаунты провайдеров не нужны. Для каждой веб-капчи зарегистрируйте виджет со своим доменом. Скопируйте пару ключей в закрытый файл `verification.env` и перезапустите службу. Не вставляйте секреты в чат, настройки группы или репозиторий.

| Режим | Публичный ключ | Секрет сервера |
| --- | --- | --- |
| [Cloudflare Turnstile](https://developers.cloudflare.com/turnstile/get-started/server-side-validation/) | `TURNSTILE_SITE_KEY` | `TURNSTILE_SECRET` |
| [hCaptcha](https://docs.hcaptcha.com/) | `HCAPTCHA_SITE_KEY` | `HCAPTCHA_SECRET` |
| [Google reCAPTCHA v2 с флажком](https://developers.google.com/recaptcha/docs/verify) | `RECAPTCHA_SITE_KEY` | `RECAPTCHA_SECRET` |

Бот передаёт браузеру только публичный ключ. Сервер проверяет подпись [initData](https://core.telegram.org/bots/webapps#validating-data-received-via-the-mini-app), срок, пользователя и идентификатор заявки. Затем он проверяет полученный токен у провайдера и сверяет домен. Сбой у провайдера даёт возможность повторить попытку до истечения таймера. Кнопка в групповой reCAPTCHA ведёт в личный чат бота, где Telegram разрешает запуск мини-приложения.

## Проверка после обновления

- `cargo test --locked` запускает тесты подписи и HTTP-обработчиков с локальной тестовой заявкой. Рабочие ключи не используются.
- `curl -fsS https://example.org/admit/healthz` проверяет доступность прокси. Ответ `401` на пустой запрос к `/admit/api/check` с JSON-объектом подтверждает, что сервер требует подписанные данные.
- Убедитесь, что добавленный путь не кэшируется, а прокси не записывает тело запросов и URL со служебным параметром сессии. Сервер принимает соединения только через loopback.
