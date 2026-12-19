# Helix и подписка ChatGPT

Проект интеграции на 19 декабря 2026 года. Доступ конкретного аккаунта ещё не проверен.

Для личного локального клиента берём [Sign in with ChatGPT с разрешением расходовать план](https://developers.openai.com/siwc/token-sharing-open-source). Rust-бэкенд работает по HTTPS напрямую. Процесс Codex, ключ API и копирование профиля не нужны. Этот вход не даёт доступ к переписке ChatGPT или Gmail. Для платного либо удалённого продукта условия потребуется пересмотреть.

## Вход и сессия

1. До первого входа создать и сохранить стабильный `ext_agent_host_id` на установку. Выбор Helix — `urn:uuid:<UUIDv4>`. Не менять при перезапуске, выходе или смене профиля. У разных хостов разные ID.
2. [Запустить OAuth](https://developers.openai.com/siwc/token-sharing-open-source/sign-in) из системного браузера. Сначала открыть слушатель только на `127.0.0.1`, выбрать свободный порт. Для каждой попытки создать свежие `state`, OIDC `nonce` и PKCE S256. Использовать одинаковый `http://127.0.0.1:<port>/auth/callback` при авторизации и обмене. Между попытками может меняться порт.
3. На `https://auth.openai.com/api/accounts/authorize` передать `response_type=code`, `resource=https://api.openai.com/v1`, параметры защиты, адрес возврата, host ID и области `openid profile email offline_access resource.invoke chatgpt.tokens.use.direct`. Для новой регистрации указать `client_id=dynamic_agent_client` и `agent_name_hint=Helix`. Позже использовать выданный `client_id` без подсказки имени.
4. Проверить `state` даже при отказе. При первом входе получить выданный `client_id` из ответа браузера. При повторном отклонить несовпадающий. Обменять код через `POST https://auth.openai.com/api/accounts/oauth/token` с выданным ID, `code_verifier`, исходными URI и ресурсом, без секрета клиента. Стандартной OIDC-библиотекой проверить подпись по JWKS, издателя, аудиторию, срок, `nonce` и соответствие `sub` выбранному аккаунту. В ответе на обмен проверить наличие разрешения `chatgpt.tokens.use.direct`. При отказе не запускать модель.
5. Хранить секреты в [macOS Keychain](https://developer.apple.com/documentation/security/keychain-services) обособленно по проверенному `sub` и выданному `client_id`. Исключить их из логов, архива, URL диагностики и окружения Bash. [Обновлять сессию](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions) одним запросом на всех агентов, атомарно заменять комплект. При выходе из аккаунта остановить запросы, попытаться отозвать сессию, очистить токены, сообщить о неподтверждённом отзыве.

## Первая реальная проверка

[Показать источник расхода](https://developers.openai.com/siwc/ui-ux-guidelines) и ссылку на [лимиты и кредиты](https://chatgpt.com/settings/usage). Проверки с генерацией расходуют план. Выполнять при явном запуске, без приватного контекста.

- **Каталог.** С тем же OAuth Bearer вызвать [GET /v1/models](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference) на `https://api.openai.com`. Показать `models[]` с `visibility=list` в серверном порядке. Найти GPT-6.3 Astra, использовать её фактический `slug`. Если её нет, показать причину остановки без автозамены.
- **Ответ.** Отправить `POST /v1/responses`. Минимальный пример после сверки идентификатора с каталогом.

```json
{"model":"gpt-6.3-astra","input":[{"role":"user","content":"Reply with OK."}],"stream":true,"store":false}
```

Успех требует события `response.completed` и ожидаемого текста. Обрыв, `response.failed` и `response.incomplete` различать даже после HTTP 200. По [правилам восстановления](https://developers.openai.com/siwc/token-sharing-open-source/errors-and-recovery) при `subscription_sharing_usage_limit_exceeded` остановить новые вызовы этой сессии и показать настройки, при `subscription_sharing_usage_unavailable` ограничить повторы и увеличивать паузы. Платный API автоматически не подключать.

## Продолжение и возможности

Все проверки входят в первую сессию реализации. При отсутствии авторизации проверить обработку локально на тестовых событиях и отдельно отметить пробел в проверке подписки.

[Ограничения HTTP](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) требуют передавать историю в `input` без `previous_response_id`. Использовать `instructions` или роль `developer`. Дописывать [все элементы output по порядку](https://developers.openai.com/api/docs/guides/reasoning), включая `phase`, время и зашифрованные рассуждения. Связывать результаты с `call_id`. После сбоя проверять исход команды перед повтором. Правки рабочей памяти версионировать. [Замена префикса](https://developers.openai.com/api/docs/guides/keep-prefix-unchanged) может лишить модель последующих рассуждений. Фон, Gmail, управление Mac и сабагентов реализует Helix локально.

| Возможность | Что считать подтверждением |
|---|---|
| [Поиск](https://developers.openai.com/api/docs/guides/tools-web-search) | Вызов с `web_search` вернул `web_search_call`, итог и кликабельную `url_citation`. Это не подтверждает доступ к плагину Deep Research. |
| [Persistent](https://developers.openai.com/api/docs/guides/persistent-reasoning) | Проверить `reasoning.experimental.persistent.deadline="24h"`, серверный `clock`, `include=["reasoning.encrypted_content"]` без `effort` и `background`. Получить `reasoning_deadline`, вернуть результат безопасного локального вызова с прежними настройками. Отсутствие новой отметки сохраняет срок. Ожидание входит в 24 часа. |
| [Расход и кэш](https://developers.openai.com/api/docs/guides/prompt-caching) | Отдельно суммировать `usage.input_tokens`, `usage.output_tokens` и `usage.input_tokens_details.cached_tokens`. Кэшированный вход уже входит в общий. Долю считать как сумму кэшированного входа, делённую на весь известный вход. Отсутствие метрики отмечать отдельно. Не обещать вечный кэш и не вычислять остаток подписки из токенов. |

В [условиях подписки](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) поиск зависит от модели и политики рабочего пространства. Доступность `clock` там не обещана. [В Pi 6 октября](https://github.com/IgorWarzocha/howaboua-agent-stuff/issues/484) через подписку получили ответ с источником от `web_search`. [В dsh 12 декабря](https://github.com/ckanner/dsh-plugin-chatgpt#readme) сервер отклонил `clock` вопреки каталогу. Это наблюдения сторонних клиентов за 2026 год.

Для каждого профиля и модели различать `Verified`, `Unavailable` и `Not tested`. При недоступном Persistent предлагать локальное продолжение с явной пометкой. Расписание запуска и пробуждение Mac остаются отдельными функциями Helix.

## Исследование с источниками

Подключать поиск как самостоятельную возможность. Для сложного исследования Astra сама решает, когда уточнить запрос, открыть источник, сверить дату, проверить цитату и выяснить расхождение. Если работа длинная, сохранять ссылки на промежуточные материалы и продолжать через локальную службу. Отдельное приложение ChatGPT для этого не запускается.

- Показывать в журнале фактические действия поиска, открытия страницы и поиска по ней, когда провайдер их вернул. Отдельно хранить ссылки на использованные источники, подпись и место в тексте. У вывода видна [кликабельная ссылка](https://developers.openai.com/api/docs/guides/tools-web-search). При потоковой сборке проверять позиции ссылок на кириллице и после разметки Markdown.
- Частное письмо, содержимое проекта и токены не переносить в публичный запрос. Если по подписке нет поиска, обозначить это. При разрешённом просмотре известных страниц показать их происхождение. Не выдавать просмотр одной страницы за работу поискового сервиса.
- Связывать доступные счётчики расхода с запросом и его дочерними вызовами. При измерении повторного запроса сравнить одну и ту же историю сразу, после паузы и после перезапуска соединения. Отдельно измерять долю кэшированного ввода и задержку. Не отправлять запросы для прогрева.
