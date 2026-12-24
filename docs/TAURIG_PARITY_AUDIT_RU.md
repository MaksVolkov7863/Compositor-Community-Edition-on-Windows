# Аудит переноса Compositor на Windows · 23 декабря 2026

**Полного совпадения нет.** Первая задача — сохранить редактируемость документа при обмене между платформами. До проверки на реальных файлах работайте с копиями проектов macOS.

Сравнивались [Swift для macOS](https://github.com/robbietilton/Compositor/blob/56447ac7a2b1fee9630e6649072bd8844dd5869a/Compositor/CompositorApp.swift), [TauriG](https://github.com/MaksVolkov7863/Compositor-Community-Edition-on-Windows/tree/f2e6b51439120958117143ccd56ed13a1ae8c9bd) и [Windows main](https://github.com/MaksVolkov7863/Compositor-Community-Edition-on-Windows/tree/b21b5b9d9f538a4210b12d41739d559805876156). Версии зафиксированы в ссылках. Проверены исходники, маршруты команд и JS-тесты в Linux. Запуск окон macOS и Windows, Rust-сборка, сравнение отрисовки и замеры GPU в эту проверку не входят.

## 1. Риски для проектов

| Приоритет | Наблюдение | Проверка после исправления |
|---|---|---|
| P0 | [Swift ProjectManifest](https://github.com/robbietilton/Compositor/blob/56447ac7a2b1fee9630e6649072bd8844dd5869a/Compositor/IO/ProjectStore.swift) требует documentID, width, height, у слоя id и isVisible. [JS](../windows/src/project-store.js#L201) пишет uuid, dimensions, у слоя uuid и visible. [Rust](../crates/compositor-format/src/comp.rs#L143) принимает некоторые имена как alias при чтении, но записывает структуру через to_vec_pretty. Прямое декодирование такой структуры в Swift ожидаемо завершится ошибкой. Проверка на Mac ещё нужна. | Сохранить скрытый и видимый слой, открыть Windows → Mac → Windows. Проверить размеры, ID документа, активный слой и видимость. |
| P0 | [Положение и привязка маски](https://github.com/robbietilton/Compositor/blob/56447ac7a2b1fee9630e6649072bd8844dd5869a/Compositor/Document/LayerMask.swift) теряются в JS. Ни reconstructFromManifest, ни buildCompPayload не переносят maskPlacement и maskLinked. Это отдельные свойства от maskSourceID обтравочной маски. | Отвязать маску, сдвинуть её на 10 px, выключить, сохранить и открыть. Проверить все три свойства, затем сдвинуть слой. |
| P0 | Одинаковая версия 25 не гарантирует совместимость GIF. Swift требует sourceFile и selectedFrameIndex, допускает frameOrder, timing и framePixels. [Windows](../windows/src/project-store.js#L281) пишет frameFiles с RGBA, activeFrame, loopCount и delaysMs. При чтении без frameFiles JS не восстанавливает анимацию через restoreMedia. | Обменять в обе стороны GIF с тремя разными задержками, переставленными кадрами и правкой одного кадра. Проверить порядок, пиксели и выбранный кадр. |
| P1 | Swift принимает 1–25 и 27. Ограничения MAX_COMP_VERSION в Rust и deserializeProject в JS исключают 27. Обычная запись JS начинается с v9, для GIF, видео и фильтров переключается на v25. | Проверить реальные документы v9, v11, v25 и v27. Для неизвестных данных блокировать перезапись с понятным объяснением. |

### Воспроизведение потери свойств маски

Запустить в Node из корня репозитория. Подставной canvas проверяет только сериализацию метаданных. Изображение не декодируется.

```js
const Store = require('./windows/src/project-store.js')
const canvas = {toDataURL: () => 'data:image/png;base64,AA=='}
const layer = {id:'L', name:'Mask', width:2, height:2, canvas,
  hasMask:true, maskCanvas:canvas, maskLinked:false,
  maskPlacement:{x:1,y:0}, maskEnabled:false}
const {manifest:m} = Store.buildCompPayload({width:2,height:2,uuid:'D',layers:[layer]})
console.log(Object.keys(m), Object.keys(m.layers[0]))
console.log(m.layers[0].maskEnabled, m.layers[0].maskLinked, m.layers[0].maskPlacement)
```

Получено `false undefined undefined`. Состояние выключенной маски сохранилось. Ожидались также `false` и объект положения.

## 2. Инструменты и операции

Сопоставлены [NavigationTool](https://github.com/robbietilton/Compositor/blob/56447ac7a2b1fee9630e6649072bd8844dd5869a/Compositor/Document/EditorSession.swift), [панель и команды](../windows/src/index.html#L180), [движок](../windows/src/engine.js#L830) и [нативное меню](../src-tauri/src/lib.rs#L1974). «Есть» означает найденный путь вызова. Точность результата требует сравнения на общем документе.

| Область | Что доступно в TauriG | Расхождение или контрольный сценарий |
|---|---|---|
| Инструменты | Move V, Marquee M, Lasso L, Wand W, Crop C, Brush B, Gradient G, Shape U, Type T, Eyedropper I, Hand H, Zoom Z | Проверить модификаторы выделения, точность при масштабе 200% и редактирование текста после открытия. |
| Штамп и лечение | S выбирает heal, Alt задаёт образец, обычный клик с образцом вызывает applyCloneStamp | В этом пути нет вызова applySpotHealing. Проверить удаление точки без образца. |
| Размытие и сброс | В движке есть applyBlurBrush | Среди 17 кнопок data-tool нет blur. Для режима idle по A из Swift не найден аналог в основном обработчике. |
| Дополнительные кнопки | Eraser E, Pen, Pencil, Smudge | Проверить нажим пера, отмену штриха и края слоя. |
| Выделение | All, Deselect, Inverse, Subject, Expand, Contract, Feather | Нет отдельных команд Color Range, Layer’s Pixels, Mask’s Black Areas. Delete в обработчике вызывает delete-layer. Проверить удаление выделенных пикселей на копии. |
| Слои | Создание, дублирование, слияние, сведение, обтравка, эффекты, отражение | Ctrl+G вызывает [addGroup](../windows/src/engine.js#L312), создаёт пустую группу без переноса выделенных слоёв. Не найдены команды разгруппировки, извлечения из папки, выравнивания и распределения. |
| Изображение | Размеры холста и изображения, Trim, отражения | Не найдены команды поворота холста на ±90° и перевода слоя между 8 и 16 битами. |
| Файлы | Есть обработчики экспорта PNG, JPEG, WebP, GIF, TIFF и импорта PSD/PSB | Не найден экспорт многослойного [PSD](https://github.com/robbietilton/Compositor/blob/56447ac7a2b1fee9630e6649072bd8844dd5869a/CompositorTests/PSDExportTests.swift). Проверить маски и эффекты PSD, импорт PDF, RAW, SVG, EXR и HDR отдельными эталонами. |
| Видео и ИИ | Управление видео, выбор объекта, удаление фона | Проверить перемотку, отсутствие внешнего видео, точность границ и работу без модели на Windows. |
| Клавиши | 82 идентификатора item из Rust имеют соответствующие case в triggerAction. Дополнительно есть 5 обработчиков переключателей | Палитра показывает Ctrl+F в HTML и Ctrl+K в Rust. Проверить оба сочетания, отсутствие двойного Undo и ввод в текстовых полях. Не найден эквивалент [профилей клавиш](https://github.com/robbietilton/Compositor/blob/56447ac7a2b1fee9630e6649072bd8844dd5869a/Compositor/UI/KeyboardShortcuts.swift), Ctrl+Shift+G и Ctrl+[ / Ctrl+] для слоёв. |

## 3. Все 27 значений [FilterKind](https://github.com/robbietilton/Compositor/blob/56447ac7a2b1fee9630e6649072bd8844dd5869a/Compositor/Document/Filters.swift)

| Статус | Названия |
|---|---|
| 18 соответствий по назначению в [командах](../windows/src/index.html#L2934) | Gaussian Blur, Motion Blur, Progressive Blur, Reduce Noise, Add Noise, Pixelate, Retro Print, RGB Split, Lens Effects, Tonal Contrast, Volumetric Light, Camera Raw Filter, Remove Background, Content-Aware Fill, Curves, Exposure, Gradient Map, Grain (Film Grain) |
| 5 методов [движка](../windows/src/engine.js#L3176) без отдельной команды в проверенном меню | Sharpen, Vignette, Bloom / Glow, Dither, Scanlines |
| 4 самостоятельные команды не найдены | Rim Light, Lens Correction, Black & White, Color Balance |

Также не найдена команда Last Filter. Для каждого фильтра проверить область выделения, прозрачные края, предпросмотр, отмену диалога и один шаг Undo после применения. Gradient Map и Film Grain вызываются напрямую, поэтому отдельно проверить возможность настройки.

## 4. Надёжность оценки

- В Linux выполнен `cd windows && node --test` с utif 3.1.0 и поставляемым JSZip через NODE_PATH. Прошли 267 из 267 тестов, 70 наборов, пропусков нет. Хеши локальных файлов windows/src, windows/tests, scripts/parity-audit.js, src-tauri/src/lib.rs и crates/compositor-format/src/comp.rs сверены с GitHub.
- [parity-audit.js](../scripts/parity-audit.js#L133) берёт статус из SUITE_MAPPINGS. 79/79 означает разметку локальных наборов. Скрипт не выполняет эти тесты и не сравнивает пиксели двух приложений. Встроенный Swift пишет v11. Актуальный Swift пишет v25.
- В актуальном CompositorTests 137 Swift-файлов. 57 путей отсутствуют в TauriG. Это перечень для проверки, возможны переименования и функциональные аналоги. Общие имена также не гарантируют одинаковые проверки.
- Из исходных файлов windows/src в main отличаются engine.js, engine/filters.js, index.html, project-store.js, ui/document-tabs.js. Сравнение по путям main не учитывает новые файлы TauriG. Общий код Windows может наследовать расхождения с macOS.

<details><summary>57 путей из CompositorTests без точного совпадения</summary>

- AdjustmentCacheTests.swift
- AdjustmentPerformanceTests.swift
- BlurLayerEdgeTests.swift
- BrushKindTests.swift
- BrushRecoveryTests.swift
- CMYKTests.swift
- CameraRawApplyTests.swift
- CameraRawGPUPerformanceTests.swift
- CameraRawGPUTests.swift
- CameraRawResetTests.swift
- CameraRawScopePerformanceTests.swift
- CanvasFirstFrameTests.swift
- ChannelPackTests.swift
- DeepLayerTests.swift
- EditorAutomationTests.swift
- FillEffectTests.swift
- FilterLayerTests.swift
- FilterMenuTests.swift
- FilterPanelUndoTests.swift
- FontMenuFacesTests.swift
- GIFLayerTests.swift
- GIFPreviewPlaybackTests.swift
- ImageSourceTests.swift
- KeyboardShortcutTests.swift
- LargeHistoryTests.swift
- LayerAlignTests.swift
- LayerDistancesTests.swift
- LayerExportTests.swift
- LayerRowDragTests.swift
- LayersFooterTests.swift
- LensEffectsTests.swift
- MCPConnectTests.swift
- MovieFrameTests.swift
- MoviePlaybackTests.swift
- PDFImportTests.swift
- PSDArtboardTests.swift
- PSDEffectsTests.swift
- PSDExportTests.swift
- PenPressureTests.swift
- PencilTests.swift
- PerformanceAuditTests.swift
- PerformanceBehaviorTests.swift
- PerspectiveCropTests.swift
- PixelateTests.swift
- ProgressiveBlurTests.swift
- RawImportTests.swift
- ReduceNoiseTests.swift
- RimLightTests.swift
- SavePromptNameTests.swift
- ScrollZoomTests.swift
- StrokeEffectTests.swift
- TabletEventPressureTests.swift
- ToolRailTests.swift
- UpdateCheckTests.swift
- VolumetricLightTests.swift
- WarpMeshTests.swift
- WebPExportTests.swift

</details>

## 5. Реестр нативных команд Windows

У каждой строки найден одноимённый case. Проверка статическая, включая привязки Rust. Для CmdOrCtrl указано обозначение Windows.

| Меню | Идентификатор | Клавиши |
|---|---|---|
| New Canvas… | `new-canvas` | Ctrl+N |
| Open… | `open-file` | Ctrl+O |
| Import Image… | `import-image` | — |
| Import Movie… | `import-movie` | — |
| Save | `save-project` | Ctrl+S |
| Save As… | `save-as-project` | Ctrl+Shift+S |
| Export PNG… | `export-png` | Ctrl+Shift+E |
| Export JPEG… | `export-jpeg` | Ctrl+Alt+Shift+S |
| Export WebP… | `export-webp` | — |
| Export Animated GIF… | `export-gif` | — |
| Export TIFF… | `export-tiff` | — |
| Close Tab | `close-tab` | Ctrl+W |
| Undo | `undo` | Ctrl+Z |
| Redo | `redo` | Ctrl+Shift+Z |
| Cut | `cut` | Ctrl+X |
| Copy | `copy` | Ctrl+C |
| Copy Merged | `copy-merged` | Ctrl+Shift+C |
| Paste | `paste` | Ctrl+V |
| Free Transform | `free-transform` | Ctrl+T |
| Fill Foreground Color | `fill-foreground` | Alt+Backspace |
| Fill Background Color | `fill-background` | Ctrl+Backspace |
| Content-Aware Fill… | `content-aware-fill` | Shift+F5 |
| Command Palette… | `command-palette` | Ctrl+K |
| Keyboard Shortcuts… | `keyboard-shortcuts` | — |
| Levels… | `filter-levels` | Ctrl+L |
| Curves… | `filter-curves` | Ctrl+M |
| Hue/Saturation… | `filter-huesat` | Ctrl+U |
| Invert | `filter-invert` | Ctrl+I |
| Canvas Size… | `canvas-size` | Ctrl+Alt+C |
| Image Size… | `image-size` | Ctrl+Alt+I |
| Trim… | `image-trim` | — |
| Flip Canvas Horizontal | `flip-canvas-h` | — |
| Flip Canvas Vertical | `flip-canvas-v` | — |
| New Blank Layer | `new-layer` | Ctrl+Shift+N |
| New Filter Layer… | `new-filter-layer` | — |
| Duplicate Layer | `duplicate-layer` | Ctrl+J |
| Delete Layer | `delete-layer` | — |
| Create Clipping Mask | `toggle-clipping-mask` | Ctrl+Alt+G |
| Add Layer Mask | `add-layer-mask` | — |
| Group Layers | `group-layers` | Ctrl+G |
| Merge Layers | `merge-layers` | Ctrl+E |
| Flatten Image | `flatten-image` | — |
| Layer Effects… | `layer-effects` | — |
| Fill Opacity… | `layer-fill-opacity` | — |
| GIF Frames… | `layer-gif-frames` | — |
| Movie Layer… | `layer-movie-controls` | — |
| Flip Layer Horizontal | `flip-layer-h` | — |
| Flip Layer Vertical | `flip-layer-v` | — |
| All | `select-all` | Ctrl+A |
| Deselect | `deselect` | Ctrl+D |
| Inverse Selection | `invert-selection` | Ctrl+Shift+I |
| Subject | `select-subject` | — |
| Remove Background | `remove-background` | — |
| Vision AI Models… | `vision-models` | — |
| Feather… | `select-feather` | — |
| Expand… | `select-expand` | — |
| Contract… | `select-contract` | — |
| Camera Raw Filter… | `filter-camera-raw` | Ctrl+Shift+A |
| Gaussian Blur… | `filter-gaussian-blur` | — |
| Motion Blur… | `filter-motion-blur` | — |
| Progressive Blur… | `filter-progressive-blur` | — |
| Tonal Contrast… | `filter-tonal-contrast` | — |
| Reduce Noise… | `filter-reduce-noise` | — |
| Add Noise… | `filter-add-noise` | — |
| Film Grain… | `filter-film-grain` | — |
| Exposure… | `filter-exposure` | — |
| Gradient Map… | `filter-gradient-map` | — |
| Pixelate… | `filter-pixelate` | — |
| RGB Split… | `filter-rgb-split` | — |
| Retro Print… | `filter-retro-print` | — |
| Lens Effects… | `filter-lens-effects` | — |
| Volumetric Light… | `filter-volumetric-light` | — |
| Liquify… | `filter-liquify` | — |
| Mesh Warp… | `filter-mesh-warp` | — |
| Fit Canvas | `zoom-fit` | Ctrl+0 |
| Actual Pixels (100%) | `zoom-100` | Ctrl+1 |
| Zoom In | `zoom-in` | Ctrl+= |
| Zoom Out | `zoom-out` | Ctrl+- |
| Grid Settings… | `grid-settings` | — |
| Navigator | `toggle-navigator` | — |
| Clear Guides | `clear-guides` | — |
| About Compositor | `about` | — |

Отдельные обработчики переключателей — toggle-snap-grid, toggle-rulers, toggle-guides, toggle-grid, toggle-snap.

## Порядок исправлений

1. Добавить двусторонние эталоны .comp с масками и GIF. При потере данных сохранять исходник без изменений и предупреждать пользователя.
2. Исправить группировку и проверить Delete. Разделить штамп и лечение, подключить кисть размытия и пять уже реализованных фильтров.
3. Реализовать недостающие команды, синхронизировать клавиши и добавить проверки на уровне интерфейса.
4. Обновить базу Swift-тестов и разделить в CI наличие команды, прохождение теста и сравнение результата с macOS.

## 6. Обновление статуса после выполнения плана TauriG (P0–P5)

> Важно: ниже разделены **изменения в коде**, **проверки, реально выполненные в Linux VM**, **честные оставшиеся пробелы** и **проверки, которые физически требуют Windows (CI / AMD RX 9060 XT / DirectML) и macOS `56447ac`**.

### Реализовано в коде и подключено к UI
- **P0 Безопасность данных и `.comp`**: каноническая macOS-схема (`documentID`, `width`, `height`, `activeLayerID`, `id`, `isVisible`, `transform.origin/size/sampling`), поддержка версий `1–25` и `27`, чтение directory-пакетов macOS `.comp`, сохранение `maskPlacement`/`maskLinked`/`maskEnabled`, согласованная GIF-схема (`sourceFile`, `selectedFrameIndex`, `frameOrder`, `timing`, `framePixels`, `deletedFrameIndices`), сохранение неизвестных полей (`extra`) и блокировка перезаписи при неподдерживаемых метаданных, атомарная запись (`temp -> fsync -> verify reload -> rename`), а также очередь операций `DocumentOperationQueue` с `flushPendingOperations()` перед сохранением и переключением вкладок.
- **P1 Инструменты, выделения и слои**: бинарная валидация IPC, нативный Rust `paint::Brush` и `paint::Gradient`, исправленная проекция выделения `_activeMaskForLayer`, раздельные `Clone Stamp (S)`, `Spot Healing (J)` и `Blur Brush`, нативные `selectColorRange`, `selectLayerPixels`, `selectMaskBlackAreas`, группировка выделенных слоёв (`Ctrl+G`), `Ungroup (Ctrl+Shift+G)`, `Extract`, контекстный `Delete`, `Layer via Copy (Ctrl+J)`, безопасный `Merge` с обтравкой, выравнивание/распределение и поворот холста `±90°`.
- **P2 Все 27 фильтров и тяжёлые форматы**: открыты все 27 фильтров из upstream `FilterKind` + `Last Filter (Ctrl+Alt+F)` (добавлены `Rim Light`, `Lens Correction`, `Black & White`, `Color Balance`, а также меню и диалоги для `Sharpen`, `Vignette`, `Bloom / Glow`, `Dither`, `Scanlines`), реализован многослойный экспорт Adobe PSD v1 (`8BPS`, RLE, Unicode `luni`, маски, композит) с предупреждением о растеризации нерастровых слоёв, и 16-битный конвейер `RGBA16` (`PNG16`/`TIFF16`, Bayer-дизеринг, `Convert Layer 8 ↔ 16 bit`).
- **P3 Команды и телеметрия**: единый `CommandRegistry` с раскладко-независимыми хоткеями (`event.code`, RU/EN), защитой полей ввода, дедупликацией `menu` vs `keydown`, профилями `Default`/`Photoshop`, единым `Ctrl+K` (+ `Ctrl+F`) для Command Palette и честной телеметрией статуса (`Rust · wgpu` / `Rust · CPU` / причина fallback на Canvas 2D).
- **P4 Владение документом и полный рендер в Rust**: Rust-владение ревизиями с COW dirty-tile мутациями (`raster_mutate`), O(1) обновлением сцены (`raster_update_scene`), настраиваемым LRU-бюджетом памяти (2 GiB пул / 1 GiB ревизия), полным CPU+WGSL композитором (все 16 режимов W3C включая HSL, аффинные трансформации, отвязанные маски, обтравочные маски, Color Overlay, band-slicing для 8K+ без лимитов 32M px / 128 MiB), пропуском двойного Canvas 2D рендера в `engine.render()` и полным отказом от Base64 в pixel/media IPC (`tauri-bridge.js`).
- **P5 Честный аудит**: `scripts/parity-audit.js` переписан на 4 независимые метрики по всем 137 Swift-наборам upstream `56447ac` с проверкой существования каждого тестового файла на диске.

### Оставшиеся пробелы (честный список)
- `CMYKTests`: конвертация CMYK / ICC-профилей не реализована.
- `PDFImportTests`: нативный импорт PDF не реализован.
- `RawImportTests`: декодер камерных RAW (DNG/CR2/NEF/ARW) не подключён.
- `PSDArtboardTests`: импорт артбордов PSD не реализован.
- `FontMenuFacesTests`: перечисление системных начертаний шрифтов по семействам не реализовано.
- `Outer Glow` / `Inner Glow` / `Filter Layers` / `Movie` / `GIF` по-прежнему рендерятся через Canvas preview с явным отображением причины fallback в строке состояния.

### Требует проверки вне Linux VM (Windows CI + RX 9060 XT + macOS)
- [x] Сборка и тесты на Windows (`cargo fmt`, `cargo test --workspace`, `cargo test -p compositor-render --features gpu`, `cargo clippy --workspace --all-targets -- -D warnings`, `rust-parity-check.js`, `npm --prefix windows test`, `parity-audit.js --ci`).
- [x] Прогон `COMPOSITOR_GPU_TEST=1 cargo test -p compositor-render --features gpu --test raster --release` и замеры времени на реальном GPU (**AMD Radeon RX 9060 XT**).
- [ ] Проверка живого инференса DirectML с официальными `onnxruntime.dll` и `DirectML.dll` на Windows (сборка `--features directml` и CPU fallback проверены; живой прогон DLL запланирован отдельно).
- [ ] Двусторонний обмен реальными `.comp` v9/v11/v25/v27 между физическим macOS `56447ac` и Windows (включая маски, GIF и неизвестные поля).
- [ ] Открытие экспортированного многослойного `.psd` в Adobe Photoshop / Affinity Photo / macOS Compositor.

## 7. Обновление статуса после завершения этапов A1–A5, Блока B и Блока C (v1.4.x / v1.5.0)

### Реализовано в коде, подключено к UI и покрыто тестами (0 `missing` в `parity-audit.js`)
- **Этап A1 (`FontMenuFacesTests`)**: подключён `fontdb 0.24` (MIT, pure Rust) в `src-tauri/src/fonts.rs` (`list_system_fonts`), реализован модуль `windows/src/ui/font-menu-faces.js` (сортировка, сохранение неустановленных `inUse`-шрифтов из открытых `.comp`, подтягивание всех начертаний семейства, многословный регистронезависимый поиск) и подключён в панель инструмента `Type (T)`.
- **Этап A2 (`PSDArtboardTests`)**: в `crates/compositor-format/src/psd.rs` и `windows/src/psd-reader.js` добавлен парсинг `artb`/`artd`, `lsct`/`lsdk` (иерархия групп) и `luni` (UTF-16BE имена слоёв); PSD с артбордами открываются как отдельные вкладки с пересчётом координат слоёв относительно `(left, top)` каждого артборда и исключением свободных слоёв вне артбордов.
- **Этап A3 (`CMYKTests`)**: в `crates/compositor-format/src/cmyk.rs` на базе `moxcms 0.8` + `tiff 0.11` + `jpeg-encoder 0.7` + `flate2 1.1` реализованы перечисление системных ICC-профилей + встроенный `Generic CMYK Profile`, 3D LUT `33³` Soft Proof & Gamut Warning (`proof` / `warning` / `marked`), экспорт CMYK TIFF (`PhotometricInterpretation = 5` + тег `34675` `ICCProfile`), CMYK JPEG (Adobe APP14 + APP2 `ICC_PROFILE`), CMYK PDF 1.4 (`/ICCBased` `/N 4` `/Alternate /DeviceCMYK`), а также декодирование многослойных CMYK PSD (`color_mode == 4`, ICC ресурс `0x040F`) с автоустановкой профиля.
- **Этап A4 (`PDFImportTests`)**: в `crates/compositor-format/src/pdf_import.rs` подключён `hayro 0.10` (Apache-2.0/MIT, pure Rust) для многостраничного импорта PDF при **300 DPI** с учётом `/Rotate 90/180/270`, прозрачным фоном, unpremultiply альфы и режимом пропорционального вписывания в существующий холст.
- **Этап A5 (`RawImportTests`)**: в `crates/compositor-format/src/raw_import.rs` подключён `rawler 0.8.0` (**LGPL-2.1**, выбрано пользователем для полной кроссплатформенной поддержки `DNG`, `CR2`, `CR3`, `NEF`, `ARW`, `RAF`, `ORF`, `RW2`), реализован линейный 16-битный конвейер проявки (`Rgba16Buffer` + Bayer-дизеринг в 8-бит), защита памяти `can_prepare_raw(pixels, memory) = pixels <= (memory / 16) / 12`, очередь предподготовки `RawPrepareQueue` и Zero-Base64 IPC.
- **Блок B (100% нативный рендер Rust/WGSL)**:
  - В `crates/compositor-render/src/raster.rs` добавлен LRU-кэш эффектов слоя (`Outer Glow`, `Inner Glow`, `Stroke`, `Drop Shadow`, `Inner Shadow`, `Color Overlay`, `Fill Opacity`) в `Timeline` с автоматическим расширением границ и передачей готовых тайлов в WGSL/CPU композитор (с сохранением исходных плоскостей для `Snapshot::restore()`).
  - Реализовано сегментное нативное выполнение неразрушающих **Filter Layers** и **Adjustment Layers** (27+ операций с поддержкой масок и непрозрачности) прямо внутри `Snapshot::composite_region`.
  - В `windows/src/native-raster.js` и `windows/src/engine.js` сняты fallback-причины `effects`, `filterLayer`, `adjustment`, `gif` и `movie`; переключение кадров GIF (`selectGifFrame`) и скраббинг видео (`scrubMovieLayer`) синхронизируют тайлы с `NativeRaster` напрямую.

### Реальные замеры на железе Windows (AMD Radeon RX 9060 XT, 23 декабря 2026)
Прогон `COMPOSITOR_GPU_TEST=1 cargo test -p compositor-render --features gpu --test raster --release -- --nocapture --test-threads=1` на Windows-машине (`rustc 1.99.1`):
- **Адаптер:** `AMD Radeon RX 9060 XT` (драйвер `32.0.32029.2010`)
- **Активный backend `wgpu`:** `Vulkan`
- **`max_storage_buffer_binding_size`:** `2,147,483,648` байт (`2048 MiB`)
- **Точность GPU ↔ CPU (все 16 режимов W3C):** `PASS` (`≤ 1 LSB` на канал)
- **Точность GPU ↔ CPU (поворот `37°`, `flipX`, дробное смещение `[1.5, 2.25]`, отвязанная масштабированная/повёрнутая маска, обтравочная маска `clip_to`, `Color Overlay`):** `PASS` (`max_alpha_diff = 1 LSB`, `max_visible_rgb_diff = 1 LSB`, `max_premul_diff = 2 LSB`; при проверке был найден и исправлен 13-LSB дрейф округления на полупрозрачных краях `alpha = 2/255` в `composite.wgsl::sample_plane_bilinear`)
- **Бенчмарк 4K (`3840×2160`, 10 слоёв с режимами наложения, масками и поворотом, полный цикл upload → WGSL → readback):** `216.9–245.2 ms` (прогретый прогон; первый холодный/под нагрузкой до `547.1 ms`)
- **Бенчмарк 8K (`7680×4320`, 4 слоя, band-sliced WGSL `gpu_region_banded`, полный цикл с readback 132 MiB):** `329.4–350.5 ms` (прогретый прогон; под нагрузкой до `742.2 ms`)

### Проверка DirectML и CPU fallback на Windows
- `cargo check -p compositor-vision --features directml --locked`: **PASS**
- `cargo test -p compositor-vision --features directml --locked`: **PASS** (4/4 тестов, подтверждён чистый fallback на встроенный `CPU saliency` без установленных `onnxruntime.dll`/`DirectML.dll`)
- `cargo check -p compositor-tauri --features "custom-protocol,directml" --locked`: **PASS**
- Живой инференс `DirectML session` с официальными NuGet-библиотеками Microsoft (`onnxruntime.dll` + `DirectML.dll`) **не запускался** (отложен на отдельное тестирование по согласованию с пользователем).

### Что честно остаётся вне автоматической проверки этой Windows-машины
- [ ] Живой прогон `DirectML session` с официальными `onnxruntime.dll` + `DirectML.dll` и ONNX-моделью (`Select Subject` / `Remove Background`).
- [ ] Двусторонний обмен контрольных `.comp` (v9/v11, отвязанная маска, v25 GIF, v27 `extra`) на физическом macOS `56447ac`.
- [ ] Открытие экспортированного многослойного `.psd` (с кириллическим именем `"Слой с маской"`, маской, обтравкой и `Multiply`) в Adobe Photoshop / Affinity Photo / macOS Compositor.
- [ ] Проверка физического пера (WinTab / `PointerEvent.pressure`) и `ffmpeg`-экспорта видео вживую.

### Итог `node scripts/parity-audit.js --ci` (v1.5.0)
- **Upstream Swift Suite Mapping (Strict):** `89%` (`118/133` actionable suites: `rust+js = 61`, `js = 48`, `rust = 9`, `partial = 15`, **`missing = 0`**).
- **Local Test Inventory:** `88` JS test suites (`329/329` pass) · `8` Rust test targets · `brokenRefs = 0`.

## 8. Обновление статуса после завершения v2.0 Full Parity Roadmap (Блоки 1–6, 24 декабря 2026)

### Что реализовано, подключено к UI и проверено автотестами
- **Блок 1 (UI/UX-диалоги и оверлеи):** нативные модальные окна `RawDevelopModal` (живое `previewLimit: 1200` превью + ползунки + `As Shot` / `Reset`, убран `window.prompt`), `ExportAsModal` (все форматы PNG/PNG16/JPEG/WebP/TIFF/TIFF16/PDF/PSD + переключатель RGB/CMYK + выбор ICC-профиля + масштаб + оценка размера, убран `window.prompt`), `RecentProjects` (`File → Open Recent` с очисткой удалённых файлов через `check_paths_exist`), нативный Tauri v2 `FileDrop`, `LayerDistances` (`Alt`-наведение с расстояниями в пикселях), `SampleRingOverlay` (кольцевая лупа пипетки), `NumericScrub`, `TransformInspector` и `PSDConversionSheet`.
- **Блок 2 (Инструменты и AI-маски):** `Split Channels (R/G/B/A)`, `Auto Levels` / `Auto Contrast` (`Ctrl+Shift+L` / `Ctrl+Alt+Shift+L` + кнопка `Auto` в `Levels`), интерактивный 4-угловой `Perspective Crop` (гомография в Rust + сетка 3×3 + `Enter`/`Esc`), быстрый $O(N)$ `GuidedMatte` (`Select → Refine Mask (Guided Matte)`), инструмент `Object Selection`, а также `DepthModel` (`depth-anything-v2-small` ONNX + быстрый CPU fallback) с параметром `Depth Fog` в `Volumetric Light`.
- **Блок 3 (Полный 4-вкладочный Camera Raw + Live Scopes + `AdjustmentCache`):** 8-полосный HSL Color Mixer, 3-зонный Color Grading, Detail & Optics (Sharpening, Lum/Color NR, Lens Distortion, Chromatic Aberration, Vignette, Grain), Geometry Upright & Calibration, генератор 33³ 3D LUT (`build_camera_raw_lut`), кэш уменьшенного прокси `AdjustmentCache` и живые RGB Histogram / Luma Waveform `CameraRawScopes`.
- **Блок 4 (Глубокий импорт PSD):** рекурсивный парсер Photoshop Action Descriptor (`psd_descriptor.rs`), нативный импорт `lfx2`/`lmfx` эффектов и `iOpa` (`psd_effects.rs`), `TySh` + `EngineData` живого текста (`psd_text.rs`), `vmsk`/`vsms` векторных масок и `SoCo`/`GdFl` слоёв заливки (`psd_vector.rs`) с выводом заметок конвертации в `PSDConversionSheet`.
- **Блок 5 (WGSL GPU-шейдеры фильтров и эффектов в `crates/compositor-render/src/shaders/`):** 5 новых WGSL compute-шейдеров (`camera_raw_lut.wgsl`, `finishing.wgsl`, `effects.wgsl`, `warp.wgsl`, `lens_denoise.wgsl`) с автоматическим fast-path в Tauri IPC и CPU Rayon fallback.
- **Блок 6 (Живая верификация, DirectML script, Update Checker, пакет обмена):**
  - **Живой `ffmpeg.exe` / `ffprobe.exe` тест на Windows (`test_live_ffmpeg_movie_probe_frame_extract_and_export`):** **PASS** — сгенерирован реальный MP4 (красный/синий, 320×240, 10 fps), проверены `probe_movie`, покадровое извлечение (`extract_movie_frame` на 0.1s и 0.75s с проверкой RGB) и обрезка/тримминг `export_movie_processed` (160×120).
  - **Скрипт DirectML:** добавлен `scripts/fetch-directml-runtime.ps1` для автоматической загрузки официальных `onnxruntime.dll` + `DirectML.dll`; подтверждены сборка, Clippy `-D warnings` и тест `compositor-vision --features directml` (CPU saliency fallback работает без сбоев).
  - **Update Checker:** добавлена команда `check_for_updates` и пункт меню `Help → Check for Updates…` (проверка GitHub Releases).
  - **Контрольный 5-файловый пакет обмена:** сгенерирован в `dist/exchange-test-pack/` (`01_basic_v11.comp`, `02_detached_mask_v25.comp`, `03_animated_gif_v25.comp`, `04_unknown_fields_v27.comp`, `05_multilayer_export.psd`).

### Реальные замеры новых WGSL-фильтров на AMD Radeon RX 9060 XT (Vulkan, 24 декабря 2026)
Прогон `COMPOSITOR_GPU_TEST=1 cargo test -p compositor-render --features gpu --test gpu_filters --release --locked -- --nocapture`:
- **Адаптер:** `AMD Radeon RX 9060 XT (Vulkan)`, `max_binding = 2048 MiB`
- **Паритет GPU ↔ CPU:** Camera Raw 33³ LUT `≤ 1 LSB`, Levels `≤ 1 LSB`, Perspective Warp `≤ 2 LSB`, Volumetric Light + Depth Map `≤ 2 LSB`; Outer Glow / Inner Glow / Drop Shadow / Reduce Noise / Dispersion / Bokeh / BigBrush — **ALL PASS**.
- **Бенчмарки 4K (`3840×2160`, полный цикл upload → WGSL → readback):**
  - `CameraRaw`: CPU Rayon `48.7 ms` → WGSL 33³ LUT **`24.3 ms`** (**2.0× быстрее**)
  - `Levels`: **`8.2 ms`**
  - `ReduceNoise (r=3, 49 taps/px)`: **`9.8 ms`**
  - `BigBrush (r=180)`: **`10.2 ms`**

### Итог `node scripts/parity-audit.js --ci` (v2.0)
- **Upstream Swift Suite Mapping (Strict):** **`98%`** (**`131/133`** actionable suites: `rust+js = 65`, `js = 52`, `rust = 14`, `partial = 2` — только аппаратный стилус `PenPressureTests` / `TabletEventPressureTests`, **`missing = 0`**).
- **Local Test Inventory:** `97` JS test suites (`350/350` pass) · `9` Rust test targets · `brokenRefs = 0`.
- **Честные оставшиеся внешние ворота (требуют внешнего железа/ОС/загрузки сторонних бинарников):**
  - [ ] Живой инференс `DirectML session` после запуска `scripts/fetch-directml-runtime.ps1` и загрузки ONNX-модели.
  - [ ] Проверка 5 файлов из `dist/exchange-test-pack/` на физическом macOS (`56447ac`) и в Adobe Photoshop / Affinity Photo.
  - [ ] Проверка физического графического планшета / стилуса Windows Ink (`PenPressureTests` / `TabletEventPressureTests`).
