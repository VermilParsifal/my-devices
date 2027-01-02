# Оформление панели задач и системных меню Windows 11

В «Экраны → Панель задач · Оформление Windows» включается управление фоном панели задач и 10 системных меню. Отключение или полный выход возвращает исходные кисти Windows. Перезапуск окна сохраняет контроллер в процессе запуска (`asInvoker`). Окно управления устройствами отдельно запрашивает повышение прав. Старую задачу автозапуска с наивысшими правами при необходимости пересоздайте через настройки приложения.

## Встроенный XAML-движок (`ShellStylerTAP`)

Сторонний Windhawk и внешний `ExplorerTAP.dll` не требуются. В репозиторий включён собственный COM TAP-модуль [shell_styler_tap.cpp](../xaml-styler/shell_styler_tap.cpp), собираемый [build-styler.ps1](../xaml-styler/build-styler.ps1) и встраиваемый в `my-devices.exe`. При запуске он распаковывается в `%LOCALAPPDATA%\my-devices\Taskbar\ShellStylerTAP-<версия>.dll` с правом `S-1-15-2-1:(RX)` для упакованных системных процессов.

Подключение использует штатный экспорт `InitializeXamlDiagnosticsEx` из `Windows.UI.Xaml.dll` и локальный именованный канал `\\.\pipe\my-devices-xaml-<pid>` с доступом только для текущего пользователя, `SYSTEM`, `Administrators` и `ALL APPLICATION PACKAGES` (`PIPE_REJECT_REMOTE_CLIENTS`).

Программный протокол канала (UTF-8, построчно):
- `HELLO pid=<pid> proc=<exe> v=1` — приветствие после подключения;
- `STYLE <группа> <режим 0..4> <AARRGGBB> <радиус> <линия 0|1>` — применяет стиль к группе и всем появляющимся элементам дерева;
- `PING` — число узлов, отслеживаемых и стилизованных элементов;
- `DUMP <макс_строк>` — снимок путей XAML-элементов (вызывается кнопкой «Снимок XAML» в `%LOCALAPPDATA%\my-devices\Taskbar\xaml-dump.txt`);
- `RESTORE` / `DETACH` — возврат исходных значений (`ReadLocalValue` / `ClearValue`) и отписка от визуального дерева.

Режимы: `0` (`normal` — восстановление исходного вида), `1` (`opaque` — сплошной цвет), `2` (`clear` — прозрачность с оттенком), `3` (`blur` — размытие с заданным радиусом), `4` (`acrylic` — акрил). Для панели задач (`Shell_TrayWnd` / `Shell_SecondaryTrayWnd`) режимы `blur`/`acrylic` используют `SetWindowCompositionAttribute` на HWND плюс слой оттенка `SolidColorBrush` на `Rectangle#BackgroundFill` (с полным сбросом WCA при `normal`, паузе и выходе), так как `CreateHostBackdropBrush()` внутри `Rectangle#BackgroundFill` в `explorer.exe` даёт чёрную заливку. Для системных XAML-меню режим `acrylic` использует штатный `Windows.UI.Xaml.Media.AcrylicBrush` (`HostBackdrop`, `TintLuminosityOpacity`, `FallbackColor=tint`), а `blur` — `XamlCompositionBrushBase` поверх `HostBackdrop` D2D1 (`GaussianBlur` + `Flood` с прямым RGBA + `Composite`). Сопоставление элементов использует прямой поиск уникальных имён и живой `VisualTreeHelper::GetParent`, поскольку `AdviseVisualTreeChange` может передавать узлы с `rel.Parent == 0`.

В Windows разрешён только **один** потребитель `InitializeXamlDiagnosticsEx` на процесс. Поэтому `ShellStylerTAP` заменяет `ExplorerTAP.dll` в `explorer.exe`. Если до запуска новой сборки Проводник уже был занят старым `ExplorerTAP.dll` или TranslucentTB, перезапустите Проводник один раз (статус отображается в `state.txt`). При трёх перезапусках одного процесса за 60 с подключение к нему ставится на паузу на 60 с. В RDP оформление приостановлено.

## Поддерживаемые элементы

| Группа | Элемент Windows | Запуск | Процесс |
|---|---|---|---|
| `taskbar` | Панель задач (7 состояний + правила окон) | — | `explorer.exe` |
| `start` | Меню «Пуск» | `Win` | `StartMenuExperienceHost.exe` |
| `search` | Поиск Windows | `Win + S` | `SearchHost.exe` |
| `notifications` | Центр уведомлений | `Win + N` | `ShellExperienceHost.exe` |
| `calendar` | Календарь | Клик по дате и времени | `ShellExperienceHost.exe` |
| `quick_settings` | Быстрые настройки | `Win + A` | `ShellHost.exe` (резерв `ShellExperienceHost.exe`) |
| `tray_overflow` | Скрытые значки трея | Стрелочка вверх в трее | `explorer.exe` |
| `taskbar_menu` | Контекстное меню панели задач | ПКМ по панели задач | `explorer.exe` |
| `start_menu_ctx` | Контекстное меню «Пуска» | `Win + X` | `explorer.exe` |
| `input_switcher` | Переключатель раскладки | `Win + Space` | `explorer.exe` |
| `desktop_menu` | Контекстное меню рабочего стола | ПКМ по рабочему столу | `explorer.exe` |

## Формат настроек и совместимость

Настройки хранятся в `%LOCALAPPDATA%\my-devices\Taskbar\appearance.json`, статус подключения — в `state.txt`, источник сброса — `original.json`. Формат TranslucentTB (семь состояний панели, `rules`, `ignored_windows`, `show_peek`) полностью сохранён. Для 10 меню добавлена необязательная секция `shell_menus`: старые файлы без неё загружаются без ошибок (меню остаются системными, пока не включены вручную или через вкладку «Все (панель + меню)»).

Вкладка «Все (панель + меню)» берёт за основу стиль рабочего стола. Выбор режима, цвета, прозрачности, радиуса или верхней линии применяет его ко всем семи состояниям панели (включая энергосбережение) и включает все 10 меню, сохраняя правила и исключения окон.

На Windows 11 build 26300 при открытии «Пуска» может быть виден и `SearchHost`. Приоритет получает «Пуск». Для окон `CoreWindow` используется отдельная проверка видимости, поскольку `EnumWindows` пропускает приложения UWP. При совпадении стилей без активных правил оба обхода пропускаются. Параметр `show_peek` сохранён, но не применяется на XAML.

## Что проверено на Windows 11 26H2 (build 26300.10253) и ограничения

- Попиксельно подтверждены причины чёрной заливки и пропуска элементов на Windows 11 26H2 (build 26300.10253):
  1. На `Shell_TrayWnd` `clear (#00000000)` показывает живые обои (`5F3E44` / `3B3430` / `795A39`), `normal` — родной акрил (`2E2421` / `2C2420` / `342719`), тогда как прежний `BackdropBlurBrush` рисовал `000000` (а `#00FF0040` давал `001000` из-за двойного умножения на альфу в `FloodEffect`). С `SetWindowCompositionAttribute` на `Shell_TrayWnd` и прозрачным `BackgroundFill` измерены `5E4943 / 4B3A33 / 6A5035` (`BLURBEHIND`) и `5D4943 / 4B3A33 / 6A5035` (`ACRYLIC`).
  2. В `StartMenuExperienceHost.exe` после перезапуска `AdviseVisualTreeChange` передавал `Border#AcrylicBorder` и `Border#AcrylicOverlay` с `rel.Parent == 0`, поэтому старый `HasAncestor` их пропускал (`fx_ok=0`). После перехода на прямое сопоставление уникальных имён и живой `VisualTreeHelper::GetParent` проверено вживую: `StartMenuExperienceHost` (`tracked=2 active=2`), `SearchHost` (`tracked=4 active=4`), `ShellHost` (`tracked=3 active=3`), `ShellExperienceHost` (`tracked=10 active=7` при `STYLE notifications`).
  3. Для меню оболочки режим `acrylic` переведён на штатный `Windows.UI.Xaml.Media.AcrylicBrush` (`HostBackdrop`, `TintLuminosityOpacity`, `FallbackColor=tint`), а в `FloodEffect` для `blur` передаётся прямой RGBA.
  4. Прошлая причина сплошного чёрного цвета — `#000000FF` (альфа `255`), размноженный вкладкой «Все»; в UI добавлены автосброс `255 → 0` при выборе прозрачных режимов, предупреждение и кнопка «Сделать прозрачным».
- Ограничение пункта 10 (меню рабочего стола): в `explorer.exe` `xaml-dump.txt` (88 строк) не содержит `CommandBarFlyout` в `Windows.UI.Xaml.dll`, а модуль `Microsoft.WindowsAppRuntime.CBS.2\Microsoft.UI.Xaml.dll` (WinUI 3) не экспортирует `InitializeXamlDiagnosticsEx`. Через `Windows.UI.Xaml`-канал современное меню рабочего стола не стилизуется; DWM-подложка на `Xaml_WindowedPopupClass` не включается, поскольку захватывает прозрачные поля тени.
- Визуальный вид `AcrylicBrush` и WCA-режимов после перезапуска `my-devices.exe` и `explorer.exe` (и переключение `blur` / `acrylic` / `clear` / `normal` на всех 9 поддерживаемых меню) требует проверки пользователем. Раздельное оформление панели на нескольких мониторах пока передаёт в `explorer.exe` стиль первой панели `bars[0]` при независимом WCA на каждом HWND.

## Проверка первого показа собственного XAML

Запуск вручную из корня проекта командой `./tools/acrylic-probe/run.ps1` на локальном рабочем столе Windows 11 с MSVC x64 и SDK 26100. Тест дважды запускает собственный XAML Island размером 300 × 120 без активации, в правом нижнем углу рабочей области. Не включён в основной процесс или автозапуск.

В контрольном запуске на Windows 11 build 26300 в первом прогоне без подготовки зафиксированы исходные цвета через 201 мс и акрил через 211 мс. С подготовкой акрил был на первом замере через 9 мс. При намеренной задержке виден серый цвет через 12 мс и акрил через 182 мс. Повторный показ дал акрил через 8 мс. Эти значения не характеризуют время открытия меню Windows.
