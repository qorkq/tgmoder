# Справочник часовых поясов

Бот ищет название города и определяет часовой пояс по координатам локально. Для работы на сервере достаточно исполняемого файла. Внешний геокодер и доступ к сети для поиска не нужны.

## Названия городов

Файл `cities.tsv.gz` получен из [GeoNames cities15000](https://download.geonames.org/export/dump/cities15000.zip) за 27 декабря 2026 года. Автор исходных данных — [GeoNames](https://www.geonames.org/). Данные и производный индекс доступны по лицензии [Creative Commons Attribution 4.0](https://creativecommons.org/licenses/by/4.0/). [Описание исходных полей](https://download.geonames.org/export/dump/readme.txt) доступно на сайте GeoNames.

Сборщик оставляет местные названия, написание латиницей и кириллические варианты. Он приводит буквы к нижнему регистру, убирает пробелы и знаки препинания и объединяет повторяющиеся пары «название и часовой пояс». В файле нет координат, численности населения или идентификаторов городов. Одному названию могут соответствовать несколько часовых поясов.

SHA-256 архива исходного снимка — `5f51364a6f016c6a957c30716a0bd2a358bd949e8f089b636e9e47fe7f1edcee`. GeoNames обновляет архив, поэтому контрольная сумма новой версии будет другой.

Справочник можно обновить из корневой папки репозитория.

```sh
mkdir -p target
curl -fL https://download.geonames.org/export/dump/cities15000.zip -o target/cities15000.zip
unzip -p target/cities15000.zip cities15000.txt | cargo run --locked --example city_index > target/cities.tsv.gz
gzip -t target/cities.tsv.gz && cp target/cities.tsv.gz data/cities.tsv.gz
cargo test --locked
```

## Границы и сезонный перевод часов

Для поиска по координатам используется [tzf-rs](https://github.com/ringsaturn/tzf-rs) с неизменённым набором границ [tzf-dist](https://github.com/ringsaturn/tzf-dist). Источник границ — [Timezone Boundary Builder](https://github.com/evansiroky/timezone-boundary-builder) на основе данных [участников OpenStreetMap](https://www.openstreetmap.org/copyright). Набор границ распространяется по [Open Database License 1.0](https://opendatacommons.org/licenses/odbl/1-0/). Рядом с границей проверьте предложенный часовой пояс по местным часам.

Правила перевода часов берутся из [базы IANA](https://www.iana.org/time-zones), встроенной через [Jiff](https://docs.rs/jiff/latest/jiff/tz/index.html). При изменении правил в конкретной стране обновите `jiff-tzdb` и пересоберите бота.
