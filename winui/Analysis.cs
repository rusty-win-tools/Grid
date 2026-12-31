using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record Condition(int field, int op, string value);
    private sealed record Query(string search, Condition[] conditions, int? sort, bool descending, bool numeric, bool sensitive);
    private Query applied = new("", [], null, false, false, false);
    private Func<Query>? readQuery;
    private Action<Condition>? addCondition;
    private ComboBox? measureField, groupField;
    private Action<int[]>? setVisibleFields;
    private TextBlock? tableNotice, studyNotice, exportNotice, exportSummary;
    private bool PendingFilter => readQuery != null &&
        JsonSerializer.Serialize(readQuery()) != JsonSerializer.Serialize(applied);

    private void RequireApplied()
    {
        if (!PendingFilter) return;
        GoTo(2);
        throw new InvalidOperationException("Apply or undo pending changes in Filter & sort first.");
    }

    private void QueryState()
    {
        var warning = ShowIf(PendingFilter);
        foreach (var notice in new[] { tableNotice, studyNotice, exportNotice })
            if (notice != null) notice.Visibility = warning;
        if (exportSummary != null && LoadedTable)
            exportSummary.Text = $"{current.GetProperty("total").GetInt64():N0} matching rows   ·   {visibleFields.Length} visible fields   ·   In applied view order";
    }

    private async Task SortBy(int field)
    {
        RequireApplied();
        bool same = applied.sort == field;
        bool clear = same && applied.descending;
        var query = applied with
        {
            sort = clear ? null : field, descending = same && !clear,
            numeric = !clear && (same ? applied.numeric : tableInfo.GetProperty("fields")[field].GetProperty("kind").ToString() == "Number")
        };
        await Apply(query);
    }

    private async Task Apply(Query query)
    {
        current = await Run(new { op = "apply", query, revision = Revision });
        applied = query;
        BuildQuery();
        BuildAnalysis();
        RenderTable();
        GoTo(1);
    }

    private void BuildQuery()
    {
        queryPage.Children.Clear();
        var search = filterSearch = new TextBox { Header = "Find text in any field, including hidden fields", Text = applied.search, MaxLength = 2048 };
        if (tableSearch != null && tableSearch.Text != search.Text) tableSearch.Text = search.Text;
        search.TextChanged += (_, _) =>
        {
            if (search == filterSearch && tableSearch != null && tableSearch.Text != search.Text) tableSearch.Text = search.Text;
            QueryState();
        };
        var caseSensitive = new CheckBox { Content = "Match case for text", IsChecked = applied.sensitive };
        var sort = Choice("Sort by", ["File order", .. names], (applied.sort ?? -1) + 1);
        var direction = Choice("Order", ["Ascending", "Descending"], applied.descending ? 1 : 0);
        var type = Choice("Compare as", ["Text", "Number"], applied.numeric ? 1 : 0);
        direction.IsEnabled = type.IsEnabled = sort.SelectedIndex > 0;
        sort.SelectionChanged += (_, _) =>
        {
            int field = sort.SelectedIndex - 1;
            direction.IsEnabled = type.IsEnabled = field >= 0;
            if (field < 0) direction.SelectedIndex = 0;
            type.SelectedIndex = field >= 0 && tableInfo.GetProperty("fields")[field].GetProperty("kind").ToString() == "Number" ? 1 : 0;
            QueryState();
        };
        direction.SelectionChanged += (_, _) => QueryState();
        type.SelectionChanged += (_, _) => QueryState();
        caseSensitive.Click += (_, _) => QueryState();
        var operations = tableInfo.GetProperty("operations");
        var labels = operations.EnumerateArray().Select(op => op.GetProperty("label").ToString()).ToArray();
        var rows = Stack();
        var conditions = new List<Func<Condition>>();
        void Add(Condition initial)
        {
            if (conditions.Count >= 12) { Notify("Use up to twelve conditions."); return; }
            var field = Choice("Field", names, initial.field);
            var op = Choice("Test", labels, initial.op);
            var value = new TextBox { Header = "Value", Text = initial.value, MaxLength = 2048 };
            OnEnter(value, () => Apply(Read()));
            void Enable() => value.IsEnabled = op.SelectedIndex >= 0 && operations[op.SelectedIndex].GetProperty("takesValue").GetBoolean();
            op.SelectionChanged += (_, _) => { Enable(); QueryState(); };
            value.TextChanged += (_, _) => QueryState();
            field.SelectionChanged += (_, _) => QueryState();
            Enable();
            Func<Condition> read = () => new(field.SelectedIndex, op.SelectedIndex, value.Text);
            conditions.Add(read);
            var row = Columns(field, op, value);
            var remove = ActionButton("Remove", () =>
            {
                conditions.Remove(read);
                rows.Children.Remove(row);
                QueryState();
                return Task.CompletedTask;
            });
            remove.VerticalAlignment = VerticalAlignment.Bottom;
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            Grid.SetColumn(remove, 3);
            row.Children.Add(remove);
            rows.Children.Add(row);
            QueryState();
        }
        addCondition = Add;
        foreach (var condition in applied.conditions) Add(condition);
        Query Read() => new(search.Text, conditions.Select(read => read()).ToArray(),
            sort.SelectedIndex <= 0 ? null : sort.SelectedIndex - 1,
            direction.SelectedIndex == 1, type.SelectedIndex == 1, caseSensitive.IsChecked == true);
        readQuery = Read;
        OnEnter(search, () => Apply(Read()));
        queryPage.Children.Add(Card(Stack(search, caseSensitive, Columns(sort, direction, type),
            Hint("Numeric order keeps non-numeric or missing values last. Ties retain file order."))));
        queryPage.Children.Add(Card(Stack(Heading("Match all conditions"), Hint("Up to twelve conditions. Numeric tests skip blanks and non-numeric values."), rows,
            ActionButton("+ Condition", () => { Add(new(0, 0, "")); return Task.CompletedTask; }))));
        queryPage.Children.Add(Bar(ActionButton("Apply to table", () => Apply(Read()), true),
            ActionButton("Undo edits", () => { BuildQuery(); return Task.CompletedTask; }),
            ActionButton("Clear and apply", () => Apply(new("", [], null, false, false, false)))));
        QueryState();
    }

    private static string Metric(JsonElement data, string key)
    {
        var number = data.GetProperty(key);
        return number.ValueKind switch
        {
            JsonValueKind.Number => number.GetDouble().ToString("G12"),
            JsonValueKind.String => number.ToString(),
            _ => "—"
        };
    }

    private void BuildAnalysis()
    {
        analysisPage.Children.Clear();
        var measure = measureField = Choice("Measure", names, Math.Max(0, measureField?.SelectedIndex ?? 0));
        var group = groupField = Choice("Group by", ["No grouping", .. names], Math.Max(0, groupField?.SelectedIndex ?? 0));
        var results = Stack();
        void Profile()
        {
            results.Children.Clear();
            if (measure.SelectedIndex < 0) return;
            var field = tableInfo.GetProperty("fields")[measure.SelectedIndex];
            results.Children.Add(Card(Stack(Heading($"{field.GetProperty("name")}   ·   Original file"),
                Hint($"{field.GetProperty("kind")}   ·   {field.GetProperty("numbers")} numeric   ·   {field.GetProperty("blanks")} blank"))));
        }
        measure.SelectionChanged += (_, _) => Profile();
        group.SelectionChanged += (_, _) => Profile();
        Profile();
        var analyze = ActionButton("Analyze", async () =>
        {
            RequireApplied();
            int field = measure.SelectedIndex;
            int? groupIndex = group.SelectedIndex == 0 ? null : group.SelectedIndex - 1;
            var data = await Run(new { op = "analyze", revision = Revision, field, group = groupIndex });
            results.Children.Clear();
            results.Children.Add(Heading($"{names[field]}  ·  {data.GetProperty("rows")} matching rows"));
            results.Children.Add(Caption($"{data.GetProperty("numbers")} numeric  ·  {data.GetProperty("blanks")} blank  ·  {data.GetProperty("other")} other text  ·  — means no numbers"));
            Border Summary(string label, string key) => Card(Stack(Caption(label), Hint(Metric(data, key))));
            results.Children.Add(Columns(Summary("Minimum", "min"), Summary("Maximum", "max"), Summary("Sum", "sum"), Summary("Mean", "mean")));
            var groups = data.GetProperty("groups");
            if (groups.GetArrayLength() == 0 || groupIndex == null) return;
            results.Children.Add(Heading($"{names[groupIndex.Value]}  ·  largest 50 groups by row count"));
            results.Children.Add(Caption("Exact values are grouped. Case and whitespace matter. Long labels may be abbreviated."));
            double peak = groups[0].GetProperty("rows").GetDouble();
            foreach (var row in groups.EnumerateArray())
            {
                string label = row.GetProperty("label").ToString();
                double count = row.GetProperty("rows").GetDouble();
                string caption = $"{(label.Length == 0 ? "(empty)" : label)}   ·   {count:N0} rows";
                var bar = new ProgressBar { Maximum = peak, Value = count };
                AutomationProperties.SetName(bar, caption);
                results.Children.Add(Card(Stack(Hint(caption), bar,
                    Caption($"Numeric: {row.GetProperty("numbers")}   •   Sum: {Metric(row, "sum")}   •   Mean: {Metric(row, "mean")}"))));
            }
        }, true);
        studyNotice = Hint("Unapplied edits. Review filters before analyzing.");
        analysisPage.Children.Add(Card(Stack(Hint("Summaries use all matching rows, not just the visible page. Text and blanks are excluded from numeric measures."),
            Columns(measure, group), studyNotice, Bar(analyze, Jump("Review filters", 2)))));
        analysisPage.Children.Add(results);
        QueryState();
    }

    private MenuFlyout FieldMenu(int index)
    {
        var flyout = new MenuFlyout();
        void Entry(string label, Action run)
        {
            var item = new MenuFlyoutItem { Text = label };
            item.Click += (_, _) => { if (!busy && !hostDialog) run(); };
            flyout.Items.Add(item);
        }
        Entry("Add condition", () =>
        {
            GoTo(2);
            addCondition?.Invoke(new(index, 0, ""));
        });
        Entry("Analyze field", () =>
        {
            if (measureField != null) measureField.SelectedIndex = index;
            GoTo(3);
        });
        Entry("Show only this field", () => setVisibleFields?.Invoke([index]));
        Entry("Hide field", () => setVisibleFields?.Invoke(visibleFields.Where(i => i != index).ToArray()));
        return flyout;
    }

    private void BuildFields()
    {
        fieldsPage.Children.Clear();
        var fields = new ListView { SelectionMode = ListViewSelectionMode.Multiple, MaxHeight = 300 };
        AutomationProperties.SetName(fields, "Fields to show in the table and include in the exported file");
        var descriptions = tableInfo.GetProperty("fields").EnumerateArray().Select((field, index) =>
            $"{index + 1}.  {field.GetProperty("name")}    •    {field.GetProperty("kind")}    •    {field.GetProperty("numbers")} numeric    •    {field.GetProperty("blanks")} blank").ToArray();
        var filter = fieldFilter = new TextBox { Header = "Filter field names  ·  Ctrl+F", MaxLength = 120 };
        var count = Caption("");
        bool syncing = false;
        int[] shown = [];
        void Count() => count.Text = $"{visibleFields.Length} of {names.Length} visible   ·   {shown.Length} names match";
        void Show()
        {
            syncing = true;
            try
            {
                shown = Enumerable.Range(0, names.Length).Where(i => names[i].Contains(filter.Text, StringComparison.CurrentCultureIgnoreCase)).ToArray();
                fields.ItemsSource = shown.Select(i => descriptions[i]).ToArray();
                var selected = visibleFields.ToHashSet();
                if (shown.Length > 0 && shown.All(selected.Contains)) fields.SelectAll();
                else for (int i = 0; i < shown.Length; i++)
                    if (selected.Contains(shown[i])) fields.SelectedItems.Add(fields.Items[i]);
                Count();
            }
            finally { syncing = false; }
        }
        void Select(int[] selection, bool refresh)
        {
            int prior = visibleFields.Length > 0 ? visibleFields[selectedColumn] : -1;
            visibleFields = selection;
            selectedColumn = Math.Max(0, Array.IndexOf(selection, prior));
            if (refresh) Show();
            else Count();
            RenderTable();
        }
        setVisibleFields = selection => Select(selection, true);
        filter.TextChanged += (_, _) => { if (fieldFilter == filter) Show(); };
        fields.SelectionChanged += (_, _) =>
        {
            if (syncing || fieldFilter != filter) return;
            var selected = visibleFields.Except(shown).ToHashSet();
            foreach (var range in fields.SelectedRanges)
                for (int i = range.FirstIndex; i <= range.LastIndex; i++) selected.Add(shown[i]);
            Select(selected.Order().ToArray(), false);
        };
        Show();
        var only = Choice("Show a single field", names);
        var bom = new CheckBox { Content = "UTF-8 BOM", IsChecked = true };
        var protect = new CheckBox { Content = "Prefix potential formulas", IsChecked = true };
        var filename = new TextBox { Header = "CSV filename", Text = Path.GetFileNameWithoutExtension(tableInfo.GetProperty("name").ToString()) + "-view", MaxLength = 230 };
        var save = ActionButton("Review export", async () =>
        {
            if (busy || choosing) return;
            RequireApplied();
            if (visibleFields.Length == 0) throw new InvalidDataException("Choose at least one field.");
            string name = filename.Text.Trim();
            if (name.Length == 0 || name.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0) throw new InvalidDataException("Enter a valid filename.");
            if (!name.EndsWith(".csv", StringComparison.OrdinalIgnoreCase)) name += ".csv";
            choosing = true;
            string? folder;
            try { folder = await OpenFolderAsync(); }
            finally { choosing = false; }
            if (folder == null || !LocalInputPaths([folder])) return;
            var revision = Revision;
            var proof = await Run(new { op = "review_export", revision, fields = visibleFields, path = Path.Combine(folder, name),
                bom = bom.IsChecked == true, protect = protect.IsChecked == true });
            ulong ticket = proof.GetProperty("ticket").GetUInt64();
            var existing = proof.GetProperty("existing");
            bool replace = existing.ValueKind == JsonValueKind.Number;
            string summary = $"{proof.GetProperty("rows")} matching rows and {proof.GetProperty("fields")} fields in view order.\n\n{proof.GetProperty("path")}" +
                (replace ? $"\n\nReplace the existing {existing.GetUInt64():N0}-byte CSV? This cannot be undone." : "") +
                (proof.GetProperty("protect").GetBoolean() ? "\n\nFormula-like text will be prefixed." : "\n\nRaw text can be interpreted as formulas by spreadsheet programs.");
            if (!await ConfirmAsync(replace ? "Replace this CSV?" : "Create a CSV?", summary, replace ? "Replace CSV" : "Export CSV"))
            {
                await CallAsync(new { op = "discard_export", ticket });
                return;
            }
            await Run(new { op = "export", revision, ticket, replace, confirmed = true });
            Notify($"Saved {name} with all matching rows.", InfoBarSeverity.Success);
        }, true);
        exportNotice = Hint("Unapplied edits. Review filters before exporting.");
        exportSummary = Caption("");
        fieldsPage.Children.Add(Card(Stack(Heading("Table and export fields"),
            Hint("Counts describe the entire imported table. Selection controls both the visible fields and CSV output."),
            Row(new Grid(), only, ActionButton("Only", () => { if (only.SelectedIndex >= 0) Select([only.SelectedIndex], true); return Task.CompletedTask; })),
            filter, Bar(ActionButton("Show all", () => { Select(Enumerable.Range(0, names.Length).ToArray(), true); return Task.CompletedTask; }),
                ActionButton("Hide all", () => { Select([], true); return Task.CompletedTask; }),
                ActionButton("Only matches", () => { if (shown.Length > 0) Select(shown, true); return Task.CompletedTask; })), count, fields)));
        fieldsPage.Children.Add(Card(Stack(Heading("Export matching rows"), exportSummary, filename, Bar(bom, protect), exportNotice,
            Bar(save, Jump("Review filters", 2)), Caption("Choose a folder, then confirm the destination. Grid never replaces the input."))));
        QueryState();
    }
}
