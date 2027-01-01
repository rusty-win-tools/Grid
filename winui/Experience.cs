using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly StackPanel openPage = new() { Spacing = 14 };
    private readonly Grid tablePage = new() { RowSpacing = 10 };
    private readonly StackPanel queryPage = new() { Spacing = 12 };
    private readonly StackPanel analysisPage = new() { Spacing = 12 };
    private readonly StackPanel fieldsPage = new() { Spacing = 12 };
    private readonly List<(Grid panel, ProgressBar progress, TextBlock message)> indicators = [];
    private readonly List<ContentControl> workAreas = [];
    private JsonElement sourceInfo, tableInfo, current;
    private string[] names = [];
    private int[] visibleFields = [];
    private int selectedColumn;
    private double columnWidth = 160;
    private TableViewport? viewport;
    private TextBox? tableSearch, filterSearch, position, fieldFilter;
    private Func<bool>? pendingOptions;
    private bool busy, choosing, stopping;
    private ulong Revision => current.GetProperty("revision").GetUInt64();
    private bool LoadedTable => names.Length > 0;
    private bool PendingOptions => pendingOptions?.Invoke() == true;

    private static StackPanel Stack(params UIElement[] elements)
    {
        var panel = new StackPanel { Spacing = 8 };
        foreach (var element in elements) panel.Children.Add(element);
        return panel;
    }

    private static TextBlock Hint(string text)
    {
        var hint = Caption(text);
        hint.TextWrapping = TextWrapping.Wrap;
        hint.TextTrimming = TextTrimming.None;
        return hint;
    }

    private static ComboBox Choice(string header, string[] options, int index = 0) => new()
    {
        Header = header, HorizontalAlignment = HorizontalAlignment.Stretch, ItemsSource = options,
        SelectedIndex = index < options.Length ? index : -1
    };
    private Button Jump(string label, int page) => ActionButton(label, () => { GoTo(page); return Task.CompletedTask; });
    private static ScrollViewer Sheet(UIElement content, double maxHeight) => new()
    {
        Content = content, MaxHeight = maxHeight, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto,
        HorizontalScrollMode = ScrollMode.Enabled, VerticalScrollMode = ScrollMode.Enabled
    };

    private void BuildPages()
    {
        ReceivePathsAsync = ReviewInput;
        EnableDrop();
        AddAccelerator(VirtualKey.O, VirtualKeyModifiers.Control, async () => { if (!busy) await GuardAsync(Inspect); });
        AddAccelerator(VirtualKey.E, VirtualKeyModifiers.Control, () => GoTo(4));
        AddAccelerator(VirtualKey.F, VirtualKeyModifiers.Control, () => FocusField(hostIndex switch
        {
            2 => filterSearch, 4 => fieldFilter, _ => tableSearch
        }));
        AddAccelerator(VirtualKey.G, VirtualKeyModifiers.Control, () => FocusField(position));
        AddAccelerator(VirtualKey.PageUp, VirtualKeyModifiers.Control, async () => await GuardAsync(() => TurnPage(-1)));
        AddAccelerator(VirtualKey.PageDown, VirtualKeyModifiers.Control, async () => await GuardAsync(() => TurnPage(1)));
        CanClosePreviewAsync = async () =>
        {
            if (choosing || stopping) return false;
            if (busy)
            {
                if (await ConfirmAsync("Cancel the running operation?", "Grid must finish cleaning up before you close the window.", "Cancel operation"))
                    await CancelOperation();
                return false;
            }
            return !(PendingFilter || PendingOptions) || await ConfirmAsync("Discard edits?", "Unapplied conditions and import settings will be lost. The source is unchanged.", "Discard");
        };
        tablePage.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        tablePage.RowDefinitions.Add(new RowDefinition());
        tablePage.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        void Page(string title, string glyph, Panel body, UIElement actions)
        {
            var message = Hint("");
            var progress = new ProgressBar { VerticalAlignment = VerticalAlignment.Center };
            AutomationProperties.SetLabeledBy(progress, message);
            var indicator = Row(new Grid(), Stack(message, progress), ActionButton("Cancel", CancelOperation));
            indicator.Visibility = Visibility.Collapsed;
            indicators.Add((indicator, progress, message));
            var area = new ContentControl
            {
                HorizontalContentAlignment = HorizontalAlignment.Stretch, VerticalContentAlignment = VerticalAlignment.Stretch,
                Content = body == tablePage ? body : new ScrollViewer { Content = body }
            };
            workAreas.Add(area);
            var layout = new Grid { RowSpacing = 8 };
            layout.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            layout.RowDefinitions.Add(new RowDefinition());
            Grid.SetRow(area, 1);
            layout.Children.Add(indicator);
            layout.Children.Add(area);
            AddPage(title, glyph, layout, commands: actions);
        }
        Page("Open", "\uE8B7", openPage, ActionButton("Choose file", Inspect, true));
        var fields = Jump("Fields & export", 4);
        ToolTipService.SetToolTip(fields, "Show fields and export CSV (Ctrl+E)");
        Page("Table", "\uE80A", tablePage, RustyUi.Toolbar(Jump("Filter & sort", 2), Jump("Analyze", 3), fields, ActionButton("Close table", CloseTable)));
        Page("Filter & sort", "\uE71C", queryPage, Jump("Table", 1));
        Page("Analyze", "\uE9D2", analysisPage, Jump("Table", 1));
        Page("Fields & export", "\uE8B5", fieldsPage, Jump("Table", 1));
        EmptyWorkspace();
    }

    private void FocusField(TextBox? field)
    {
        if (busy || choosing) return;
        if (field == null) { GoTo(0); return; }
        GoTo(field == filterSearch ? 2 : field == fieldFilter ? 4 : 1);
        field.Focus(FocusState.Keyboard);
        field.SelectAll();
        field.StartBringIntoView();
    }

    private void OnEnter(TextBox box, Func<Task> action) => box.KeyDown += async (_, args) =>
    {
        if (args.Key != VirtualKey.Enter || busy) return;
        args.Handled = true;
        await GuardAsync(action);
    };

    private void EnableDrop()
    {
        Root.AllowDrop = true;
        Root.DragOver += (_, args) =>
        {
            if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            args.Handled = true;
            args.AcceptedOperation = busy || choosing || hostDialog ? DataPackageOperation.None : DataPackageOperation.Copy;
            args.DragUIOverride.Caption = "Review a table before importing";
        };
        Root.Drop += async (_, args) =>
        {
            if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            args.Handled = true;
            if (busy || choosing || hostDialog || hostCheckingClose) return;
            await GuardAsync(async () =>
            {
                string path;
                var deferral = args.GetDeferral();
                try
                {
                    var items = await args.DataView.GetStorageItemsAsync();
                    if (items.Count != 1 || items[0] is not StorageFile file || string.IsNullOrWhiteSpace(file.Path))
                        throw new InvalidDataException("Drop one local file, not a folder.");
                    path = file.Path;
                }
                finally { deferral.Complete(); }
                if (!hostClosing && !hostCheckingClose && !hostDialog) await ReviewInput([path]);
            });
        };
    }

    private void EmptyWorkspace()
    {
        names = [];
        visibleFields = [];
        readQuery = null;
        filterSearch = tableSearch = position = fieldFilter = null;
        addCondition = null;
        measureField = groupField = null;
        setVisibleFields = null;
        exportSummary = null;
        tableNotice = studyNotice = exportNotice = null;
        viewport = null;
        pendingOptions = null;
        sourceInfo = tableInfo = current = default;
        openPage.Children.Clear();
        openPage.Children.Add(RustyUi.Empty("\uE8B7", "Drop a local table here",
            "Choose a file with Ctrl+O, then check its import settings. The source is never changed."));
        Grid Format(string type, string extensions, string note) => RustyUi.Cells(
            (RustyUi.Cell(type), 1), (Hint(extensions), 1.6), (Hint(note), 2.5));
        openPage.Children.Add(RustyUi.Inset(Stack(
            Format("Text", "CSV, TSV", "Check separators, quotes and encoding against the sample."),
            Format("Workbook", "XLSX, XLS, XLSB, XLSM, ODS", "Choose a worksheet and skip any title rows."),
            Format("Parquet", "PARQUET", "Inspect the fields in a flat, unencrypted file."))));
        openPage.Children.Add(Hint("Allow disk space for the expanded table. Closing it removes the local index."));
        foreach (var page in new Panel[] { tablePage, queryPage, analysisPage, fieldsPage })
        {
            page.Children.Clear();
            page.Children.Add(Stack(RustyUi.Empty("\uE80A", "No table open",
                "Drop a file or open one with Ctrl+O, then review the settings and import the table."), Jump("Open", 0)));
        }
    }

    private async Task CancelOperation()
    {
        if (!busy || stopping) return;
        stopping = true;
        await CallAsync(new { op = "cancel" });
    }

    private async Task<JsonElement> Run(object command)
    {
        if (busy || choosing) throw new InvalidOperationException("Finish or cancel the current operation first.");
        busy = true;
        var elapsed = System.Diagnostics.Stopwatch.StartNew();
        foreach (var area in workAreas) area.IsEnabled = false;
        try
        {
            var status = await CallAsync(command);
            while (status.GetProperty("busy").GetBoolean())
            {
                foreach (var (panel, progress, message) in indicators)
                {
                    panel.Visibility = Visibility.Visible;
                    var percent = status.GetProperty("percent");
                    progress.IsIndeterminate = percent.ValueKind != JsonValueKind.Number;
                    if (!progress.IsIndeterminate) progress.Value = percent.GetDouble();
                    message.Text = stopping ? "Stopping and cleaning up…" :
                        $"{status.GetProperty("stage")}   ·   {status.GetProperty("records").GetUInt64():N0} records   ·   {elapsed.Elapsed.TotalSeconds:F0}s";
                }
                await Task.Delay(110);
                status = await CallAsync(new { op = "status" });
            }
            return status.GetProperty("result");
        }
        finally
        {
            busy = stopping = false;
            foreach (var area in workAreas) area.IsEnabled = true;
            foreach (var item in indicators) item.panel.Visibility = Visibility.Collapsed;
            if (!hostClosing) Root.DispatcherQueue.TryEnqueue(() => viewport?.Refresh());
        }
    }

    private async Task Inspect()
    {
        if (busy || choosing) return;
        choosing = true;
        string? path;
        try { path = await OpenFileAsync(".csv", ".tsv", ".xlsx", ".xls", ".xlsb", ".xlsm", ".ods", ".parquet"); }
        finally { choosing = false; }
        if (path != null) await ReviewInput([path]);
    }

    private async Task ReviewInput(string[] paths)
    {
        if (busy || choosing) throw new InvalidOperationException("Complete or cancel the current operation first.");
        if (paths is not [var path] || !LocalInputPaths(paths))
            throw new InvalidDataException("Choose one table on a local drive.");
        if (PendingOptions && !await ConfirmAsync("Replace import settings?", "The current table and its filters will stay available.", "Replace")) return;
        sourceInfo = await Run(new { op = "inspect", paths });
        string kind = sourceInfo.GetProperty("kind").ToString();
        var token = sourceInfo.GetProperty("token").GetUInt64();
        var fileName = Heading(sourceInfo.GetProperty("name").ToString());
        ToolTipService.SetToolTip(fileName, path);
        var location = Hint(path);
        location.IsTextSelectionEnabled = true;
        var controls = Stack(Row(new Grid(), fileName, RustyUi.Badge($"{sourceInfo.GetProperty("bytes").GetUInt64():N0} bytes")), location);
        var separator = Choice("Separator", ["Comma", "Tab", "Semicolon", "Pipe"],
            kind == "text" ? sourceInfo.GetProperty("separator").GetInt32() : 0);
        var quote = Choice("Quote handling", ["Double", "Single", "Off"]);
        var encoding = Choice("Encoding", ["UTF-8 / BOM", "Windows-1252"]);
        var sheet = Choice("Worksheet", kind == "book" ? sourceInfo.GetProperty("sheets").EnumerateArray().Select(s => s.ToString()).ToArray() : []);
        var header = new CheckBox { Content = new TextBlock { Text = "First record contains field names", TextWrapping = TextWrapping.Wrap },
            IsChecked = true, VerticalAlignment = VerticalAlignment.Bottom };
        var skip = new NumberBox { Header = "Skip first records", Minimum = 0, Maximum = uint.MaxValue, Value = 0 };
        var samplePanel = Stack();
        object Settings() => new { separator.SelectedIndex, quote = quote.SelectedIndex, encoding = encoding.SelectedIndex,
            sheet = sheet.SelectedIndex, header.IsChecked, skip.Value };
        var previousSettings = Settings();
        pendingOptions = () => !previousSettings.Equals(Settings());
        object Options()
        {
            if (skip.Value != Math.Truncate(skip.Value) || !double.IsFinite(skip.Value)) throw new InvalidDataException("Enter a whole number of records to skip.");
            return new { separator = separator.SelectedIndex, quote = quote.SelectedIndex, legacy = encoding.SelectedIndex == 1,
                sheet = Math.Max(0, sheet.SelectedIndex), header = header.IsChecked == true, skip = (uint)skip.Value };
        }
        void Sample(JsonElement data)
        {
            var records = data.GetProperty("sample").EnumerateArray().ToArray();
            int columns = records.Length == 0 ? 0 : records.Max(record => record.GetArrayLength());
            var sample = Stack();
            sample.Spacing = 2;
            foreach (var record in records)
            {
                bool heading = sample.Children.Count == 0 && header.IsChecked == true;
                var cells = new (FrameworkElement, double)[columns];
                for (int i = 0; i < columns; i++)
                {
                    var text = i < record.GetArrayLength() ? record[i].ToString() : "";
                    var cell = RustyUi.Cell(text);
                    if (heading) cell.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
                    cells[i] = (cell, 1);
                }
                var row = RustyUi.Cells(cells);
                row.Width = columns * 148;
                row.Padding = new Thickness(8, 5, 8, 5);
                var strip = heading ? RustyUi.Inset(row) : new Border { Child = row };
                strip.Padding = new Thickness(0);
                sample.Children.Add(strip);
            }
            samplePanel.Children.Clear();
            samplePanel.Children.Add(Heading("Record sample"));
            samplePanel.Children.Add(Hint("Up to five records and twelve fields from the first 64 KiB."));
            if (columns == 0) samplePanel.Children.Add(Hint("No rows remain in this sample. Check how many records are skipped."));
            else
            {
                var view = Sheet(sample, 220);
                AutomationProperties.SetName(view, "Sample records using the current import settings");
                samplePanel.Children.Add(view);
            }
        }
        int sampleGeneration = 0;
        async Task RefreshSample(bool delay)
        {
            int generation = ++sampleGeneration;
            if (delay) await Task.Delay(180);
            if (hostClosing || busy || generation != sampleGeneration || sourceInfo.ValueKind != JsonValueKind.Object ||
                sourceInfo.GetProperty("token").GetUInt64() != token) return;
            var data = await CallAsync(new { op = "sample", token, options = Options() });
            if (generation == sampleGeneration && !hostClosing) Sample(data);
        }
        if (kind == "text")
        {
            controls.Children.Add(RustyUi.Tiles(new[] { separator, quote, encoding }, 158, 3));
            Sample(sourceInfo);
            foreach (var option in new[] { separator, quote, encoding })
                option.SelectionChanged += async (_, _) => await GuardAsync(() => RefreshSample(true));
            skip.ValueChanged += async (_, _) => await GuardAsync(() => RefreshSample(true));
            header.Click += async (_, _) => await GuardAsync(() => RefreshSample(false));
        }
        else if (kind == "book") controls.Children.Add(sheet);
        else
        {
            var fields = sourceInfo.GetProperty("fields");
            samplePanel.Children.Add(Heading($"Parquet schema  ·  {fields.GetArrayLength()} fields"));
            samplePanel.Children.Add(Hint($"{sourceInfo.GetProperty("rows")} records. Field names come from the schema."));
            var list = new ListView { SelectionMode = ListViewSelectionMode.None, MaxHeight = 330,
                ItemsSource = fields.EnumerateArray().Select((f, i) => $"{i + 1}.  {f}").ToArray() };
            AutomationProperties.SetName(list, "Fields from the Parquet schema");
            samplePanel.Children.Add(list);
        }
        if (kind != "parquet") controls.Children.Add(RustyUi.Pair(skip, header, 440, .7));
        var actions = RustyUi.Toolbar(ActionButton("Import table", async () =>
        {
            if (LoadedTable && !await ConfirmAsync("Replace the current table?", "The private index and filters will be replaced only after a successful import.", "Import")) return;
            var opened = await Run(new { op = "import", token, options = Options() });
            previousSettings = Settings();
            current = tableInfo = opened;
            names = opened.GetProperty("fields").EnumerateArray().Select(f => f.GetProperty("name").ToString()).ToArray();
            visibleFields = Enumerable.Range(0, names.Length).ToArray();
            selectedColumn = 0;
            measureField = groupField = null;
            applied = new("", [], null, false, false, false);
            BuildFields();
            BuildQuery();
            BuildAnalysis();
            RenderTable();
            GoTo(1);
        }, true));
        if (kind == "text") actions.Children.Add(ActionButton("Refresh sample", () => RefreshSample(false)));
        if (LoadedTable) actions.Children.Add(Jump("Current table", 1));
        controls.Children.Add(actions);
        openPage.Children.Clear();
        if (kind == "parquet") openPage.Children.Add(RustyUi.Pair(Card(controls), Card(samplePanel), 740));
        else
        {
            openPage.Children.Add(Card(controls));
            if (kind == "text") openPage.Children.Add(Card(samplePanel));
        }
        openPage.Children.Add(Hint("Import builds a local index. The source stays unchanged and an existing table remains available if import fails."));
        GoTo(0);
    }

    private async Task CloseTable()
    {
        if (busy || choosing) return;
        if (!LoadedTable) { GoTo(0); return; }
        if (!await ConfirmAsync("Close this table?", "Remove the local working index and discard all view settings? Your source file is unchanged.", "Close table")) return;
        await Run(new { op = "close", revision = Revision });
        EmptyWorkspace();
        GoTo(0);
    }

    private Task TurnPage(int direction)
    {
        if (busy || !LoadedTable || hostIndex != 1) return Task.CompletedTask;
        var offset = current.GetProperty("offset").GetInt64() + direction * current.GetProperty("limit").GetInt32();
        return offset < 0 || offset >= current.GetProperty("total").GetInt64() ? Task.CompletedTask : PageAt(offset, true);
    }

    private async Task PageAt(long target, bool focus = false)
    {
        if (busy || target < 0 || target >= current.GetProperty("total").GetInt64()) return;
        int limit = current.GetProperty("limit").GetInt32();
        var offset = target / limit * limit;
        int inPage = (int)(target - offset);
        if (offset == current.GetProperty("offset").GetInt64())
        {
            viewport?.MoveTo(inPage, selectedColumn, true);
            return;
        }
        current = await Run(new { op = "page", revision = Revision, offset });
        RenderTable(inPage, focus);
    }

    private void RenderTable(int row = 0, bool focus = false)
    {
        viewport = null;
        position = null;
        tablePage.Children.Clear();
        long offset = current.GetProperty("offset").GetInt64(), total = current.GetProperty("total").GetInt64();
        int limit = current.GetProperty("limit").GetInt32();
        long end = offset + current.GetProperty("rows").GetArrayLength();
        string sheet = tableInfo.GetProperty("sheet").ToString();
        var title = Heading(tableInfo.GetProperty("name").ToString() + (sheet.Length == 0 ? "" : $"  ·  {sheet}"));
        ToolTipService.SetToolTip(title, title.Text);
        var counts = RustyUi.Badge($"{total:N0} of {tableInfo.GetProperty("total").GetInt64():N0} rows  ·  {visibleFields.Length} fields");
        var controls = Stack(Row(new Grid(), title, counts));
        tablePage.Children.Add(controls);
        var search = tableSearch = new TextBox { PlaceholderText = "Find across all fields  ·  Ctrl+F", MaxLength = 2048, Text = filterSearch?.Text ?? applied.search };
        AutomationProperties.SetName(search, "Search all fields including hidden fields");
        search.TextChanged += (_, _) =>
        {
            if (search == tableSearch && filterSearch != null && filterSearch.Text != search.Text) filterSearch.Text = search.Text;
        };
        Task Find() => Apply((readQuery?.Invoke() ?? applied) with { search = search.Text });
        OnEnter(search, Find);
        var clear = IconButton("\uE711", "Clear search and apply");
        clear.Click += async (_, _) =>
        {
            if (busy || choosing) return;
            search.Text = "";
            await GuardAsync(Find);
        };
        var find = Row(new Grid(), search, RustyUi.Toolbar(ActionButton("Apply", Find, true), clear));
        tableNotice = Hint("Unapplied edits. Apply or review Filter & sort before analyzing or exporting.");
        if (visibleFields.Length == 0 || total == 0) controls.Children.Add(find);
        controls.Children.Add(tableNotice);
        QueryState();
        if (visibleFields.Length == 0)
        {
            controls.Children.Add(RustyUi.Empty("\uE8B5", "All fields are hidden", "Show all fields or choose individual ones in Fields & export."));
            controls.Children.Add(ActionButton("Show all fields", () =>
            {
                setVisibleFields?.Invoke(Enumerable.Range(0, names.Length).ToArray());
                return Task.CompletedTask;
            }));
            return;
        }
        if (total == 0)
        {
            if (tableInfo.GetProperty("total").GetInt64() == 0)
                controls.Children.Add(RustyUi.Empty("\uE80A", "No data rows", "Only field names were imported. Review the field-name and skip settings on Open."));
            else
            {
                controls.Children.Add(RustyUi.Empty("\uE721", "No matching rows", "Adjust the search or review the conditions in Filter & sort."));
                controls.Children.Add(ActionButton("Clear search, filters and sort", () => Apply(new("", [], null, false, false, false))));
            }
            return;
        }
        var jump = position = new TextBox { PlaceholderText = "Row #", Width = 98, MaxLength = 26 };
        AutomationProperties.SetName(jump, "Jump to result row (Ctrl+G)");
        var previous = IconButton("\uE76B", "Previous page (Ctrl+Page Up)");
        var next = IconButton("\uE76C", "Next page (Ctrl+Page Down)");
        previous.Click += async (_, _) => await GuardAsync(() => PageAt(Math.Max(0, offset - limit)));
        next.Click += async (_, _) => await GuardAsync(() => PageAt(end));
        previous.IsEnabled = offset > 0;
        next.IsEnabled = end < total;
        Task Go()
        {
            if (!long.TryParse(jump.Text.Replace(",", ""), out long n) || n < 1 || n > total)
                throw new InvalidDataException("Enter a row number in this result.");
            return PageAt(n - 1, true);
        }
        OnEnter(jump, Go);
        var width = new Slider { Minimum = 90, Maximum = 440, StepFrequency = 10, Value = columnWidth, VerticalAlignment = VerticalAlignment.Center };
        AutomationProperties.SetName(width, "Column width in pixels");
        var pixels = Caption($"Width {columnWidth:F0}");
        width.ValueChanged += (_, args) =>
        {
            columnWidth = args.NewValue;
            pixels.Text = $"Width {columnWidth:F0}";
            viewport?.Resize(columnWidth);
        };
        var first = ActionButton("First", () => PageAt(0));
        var last = ActionButton("Last", () => PageAt((total - 1) / limit * limit));
        first.IsEnabled = offset > 0;
        last.IsEnabled = end < total;
        var fieldJump = new ComboBox { Width = 155, ItemsSource = visibleFields.Select(i => names[i]).ToArray(), PlaceholderText = "Go to field" };
        AutomationProperties.SetName(fieldJump, "Go to a visible field");
        fieldJump.SelectionChanged += (_, _) =>
        {
            if (fieldJump.SelectedIndex >= 0) viewport?.MoveToField(fieldJump.SelectedIndex);
        };
        pixels.VerticalAlignment = VerticalAlignment.Center;
        controls.Children.Insert(1, RustyUi.Pair(find, Row(fieldJump, width, pixels), 680, 1.1));
        var pager = RustyUi.Toolbar(first, previous, next, last, jump, ActionButton("Go", Go));
        var range = Hint($"Results {offset + 1:N0}–{end:N0}   ·   Select a heading to sort, or right-click for field options.");
        range.VerticalAlignment = VerticalAlignment.Center;
        var footer = RustyUi.Pair(range, pager, 660, .75);
        Grid.SetRow(footer, 2);
        viewport = new TableViewport(this, current, row, focus);
        var table = Card(viewport.Layout);
        table.Padding = new Thickness(6);
        Grid.SetRow(table, 1);
        tablePage.Children.Add(table);
        tablePage.Children.Add(footer);
    }

    private async Task InspectCell(ulong row, int field, bool copy = false)
    {
        if (busy || hostDialog) return;
        string value = (await Run(new { op = "cell", revision = Revision, row, field })).ToString();
        int length = Math.Min(32000, value.Length);
        if (length < value.Length && char.IsHighSurrogate(value[length - 1])) length--;
        var preview = new TextBox { Header = names[field], AcceptsReturn = true, IsReadOnly = true, TextWrapping = TextWrapping.Wrap,
            PlaceholderText = "Blank cell", Text = length < value.Length ? value[..length] + "…" : value, Height = 220 };
        var dialog = new ContentDialog { XamlRoot = Root.XamlRoot, RequestedTheme = Root.RequestedTheme, Title = $"Source row {row}",
            Content = Stack(preview, Hint($"{value.Length:N0} characters. Copy uses the entire value.")),
            PrimaryButtonText = "Copy value", CloseButtonText = "Close" };
        if (!copy && !hostDialog && !hostClosing)
        {
            hostDialog = true;
            try { copy = await dialog.ShowAsync() == ContentDialogResult.Primary; }
            finally { hostDialog = false; }
        }
        if (copy)
        {
            var data = new DataPackage();
            data.SetText(value);
            if (!Clipboard.SetContentWithOptions(data, new ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false }))
                throw new InvalidOperationException("Could not copy the value.");
            Notify("Cell copied.");
        }
    }
}
