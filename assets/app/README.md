# DB Hero

Исходный знак создан встроенным инструментом imagegen. Промпт приведён ниже.

> Create a single premium desktop app icon for DB Hero, a professional database IDE. Square 1:1 transparent PNG. Single large graphite rounded-square tile with a subtle beveled edge, tight transparent outer margin. At its center one unmistakable bold original mark: a bright electric blue database cylinder formed of three broad, slightly separated stacked tiers. Its top is a pale ice-blue elliptical disk. The lowest tier tapers to a crisp central downward shield point, creating a unified heroic shield silhouette. Deep cobalt side shading, luminous sky-blue faces, restrained satin enamel depth. Front-facing, symmetrical, strong graphic silhouette with dark gaps, very legible at 16 pixels. Occupy most of the tile with the symbol. Elegant modern macOS utility polish, clean geometry, no text, no lettering, no badges, no star, no face, no terminal glyph, no UI, no surrounding scene or mockup. Outside the squircle must be fully transparent.

Файлы для поставки приложения

- Windows использует `db-hero.ico` как ресурс 1 в EXE.
- macOS использует `db-hero.icns` в Contents/Resources. Имя задано в Info.plist.
- Linux использует `db-hero.png` и файл запуска db-hero.desktop. Имя совпадает с app_id.

Команда `sh dev/package-desktop.sh` собирает пакет для текущей системы macOS или Linux в target/desktop. Для Linux скопируйте содержимое каталога usr в выбранный префикс установки, например ~/.local. Каталог bin должен быть в PATH.
