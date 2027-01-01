using System.Text.Json;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Windows.Foundation;
using Windows.System;
using Windows.UI.Core;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed class TableViewport
    {
        private const int Height = 34;
        private readonly MainWindow owner;
        private readonly int[] fields;
        private readonly bool[] numeric;
        private readonly ulong[] sources;
        private readonly Dictionary<int, string[]> values = [];
        private readonly long offset;
        private readonly ulong revision;
        private readonly Canvas headers = new(), numbers = new(), body = new();
        private readonly ScrollViewer scroll;
        private readonly Dictionary<int, Button> cells = [], headings = [];
        private readonly Dictionary<int, TextBlock> labels = [];
        private readonly Stack<Button> recycled = new();
        private double width;
        private int first, end, active;
        private int? focusWhenVisible;
        private bool fetching;
        public Grid Layout { get; } = new() { ColumnSpacing = 4, RowSpacing = 4 };

        public TableViewport(MainWindow owner, JsonElement page, int start, bool focus)
        {
            this.owner = owner;
            width = owner.columnWidth;
            fields = owner.visibleFields;
            var profiles = owner.tableInfo.GetProperty("fields");
            numeric = fields.Select(i => profiles[i].GetProperty("kind").ToString() == "Number").ToArray();
            offset = page.GetProperty("offset").GetInt64();
            revision = owner.Revision;
            var rows = page.GetProperty("rows");
            sources = new ulong[rows.GetArrayLength()];
            int index = 0;
            foreach (var row in rows.EnumerateArray())
            {
                sources[index] = row.GetProperty("source").GetUInt64();
                int field = 0;
                foreach (var cell in row.GetProperty("cells").EnumerateArray())
                {
                    if (index == 0) values[field] = new string[sources.Length];
                    values[field++][index] = cell.ToString();
                }
                index++;
            }

            body.Width = fields.Length * width;
            body.Height = sources.Length * Height;
            scroll = new ScrollViewer
            {
                Content = body, HorizontalScrollBarVisibility = ScrollBarVisibility.Auto, VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                HorizontalScrollMode = ScrollMode.Enabled, VerticalScrollMode = ScrollMode.Enabled, ZoomMode = ZoomMode.Disabled,
                HorizontalContentAlignment = HorizontalAlignment.Left, VerticalContentAlignment = VerticalAlignment.Top
            };
            AutomationProperties.SetName(scroll, "Results. Use arrow keys to move between values, Enter to inspect, Ctrl+C to copy.");
            Layout.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(84) });
            Layout.ColumnDefinitions.Add(new ColumnDefinition());
            Layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(36) });
            Layout.RowDefinitions.Add(new RowDefinition());
            Grid.SetColumn(headers, 1);
            Grid.SetRow(numbers, 1);
            Grid.SetColumn(scroll, 1);
            Grid.SetRow(scroll, 1);
            var corner = RustyUi.Inset(RustyUi.Cell("Source #", true, true));
            corner.Padding = new Thickness(4, 0, 8, 0);
            ToolTipService.SetToolTip(corner, "Original data row in the imported table");
            Layout.Children.Add(corner);
            Layout.Children.Add(headers);
            Layout.Children.Add(numbers);
            Layout.Children.Add(scroll);
            foreach (var canvas in new[] { headers, numbers })
                canvas.SizeChanged += (_, args) => canvas.Clip = new RectangleGeometry { Rect = new Rect(0, 0, args.NewSize.Width, args.NewSize.Height) };
            scroll.SizeChanged += (_, _) => Refresh();
            scroll.ViewChanged += (_, _) => Refresh();
            scroll.PreviewKeyDown += Navigate;
            void Loaded(object sender, RoutedEventArgs args)
            {
                scroll.Loaded -= Loaded;
                MoveTo(start, owner.selectedColumn, focus);
            }
            scroll.Loaded += Loaded;
        }

        public void Resize(double pixels)
        {
            double column = scroll.HorizontalOffset / width;
            width = pixels;
            body.Width = width * fields.Length;
            scroll.ChangeView(column * width, null, null, true);
            Refresh();
        }

        public void MoveToField(int column)
        {
            int firstRow = (int)(scroll.VerticalOffset / Height);
            int row = active / fields.Length;
            if (row < firstRow || row >= firstRow + scroll.ViewportHeight / Height) row = firstRow;
            MoveTo(row, column, true);
        }

        private Button NewCell()
        {
            var text = new TextBlock { TextTrimming = TextTrimming.CharacterEllipsis, IsHitTestVisible = false };
            Typography.SetNumeralAlignment(text, FontNumeralAlignment.Tabular);
            var button = new Button
            {
                Style = StyleFor("SubtleButtonStyle"), Height = Height - 1, Padding = new Thickness(7, 1, 7, 1),
                HorizontalContentAlignment = HorizontalAlignment.Stretch,
                Content = text
            };
            button.Click += async (_, _) =>
            {
                int id = (int)button.Tag;
                await owner.GuardAsync(() => owner.InspectCell(sources[id / fields.Length], fields[id % fields.Length]));
            };
            button.GotFocus += (_, _) => Activate((int)button.Tag);
            return button;
        }

        private void Activate(int id)
        {
            if (owner.viewport != this) return;
            if (cells.TryGetValue(active, out var prior)) prior.IsTabStop = false;
            active = id;
            owner.selectedColumn = id % fields.Length;
            if (cells.TryGetValue(id, out var next)) next.IsTabStop = true;
        }

        private async void Navigate(object sender, KeyRoutedEventArgs args)
        {
            if (owner.busy || owner.hostDialog || !cells.TryGetValue(active, out var control) || control.FocusState == FocusState.Unfocused) return;
            int column = active % fields.Length;
            long position = offset + active / fields.Length;
            bool ctrl = (InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Control) & CoreVirtualKeyStates.Down) != 0;
            switch (args.Key)
            {
                case VirtualKey.Left: column--; break;
                case VirtualKey.Right: column++; break;
                case VirtualKey.Up: position--; break;
                case VirtualKey.Down: position++; break;
                case VirtualKey.Home: column = 0; if (ctrl) position = 0; break;
                case VirtualKey.End: column = fields.Length - 1; if (ctrl) position = owner.current.GetProperty("total").GetInt64() - 1; break;
                case VirtualKey.PageUp when !ctrl: position = Math.Max(0, position - Math.Max(1, (int)(scroll.ViewportHeight / Height) - 1)); break;
                case VirtualKey.PageDown when !ctrl: position = Math.Min(owner.current.GetProperty("total").GetInt64() - 1,
                    position + Math.Max(1, (int)(scroll.ViewportHeight / Height) - 1)); break;
                case VirtualKey.C when ctrl:
                    args.Handled = true;
                    await owner.GuardAsync(() => owner.InspectCell(sources[active / fields.Length], fields[column], true));
                    return;
                default: return;
            }
            args.Handled = true;
            owner.selectedColumn = Math.Clamp(column, 0, fields.Length - 1);
            await owner.GuardAsync(() => owner.PageAt(position, true));
        }

        public void MoveTo(int row, int column, bool focus)
        {
            if (owner.viewport != this || sources.Length == 0) return;
            row = Math.Clamp(row, 0, sources.Length - 1);
            column = Math.Clamp(column, 0, fields.Length - 1);
            int id = row * fields.Length + column;
            Activate(id);
            focusWhenVisible = focus ? id : null;
            static double Offset(double start, double length, double current, double viewport) =>
                start < current || length > viewport ? start : Math.Max(current, start + length - viewport);
            double x = Offset(column * width, width, scroll.HorizontalOffset, scroll.ViewportWidth);
            double y = Offset(row * Height, Height, scroll.VerticalOffset, scroll.ViewportHeight);
            scroll.ChangeView(x, y, null, true);
            Refresh();
        }

        public void Refresh(bool updateValues = false)
        {
            if (owner.viewport != this || scroll.ViewportWidth <= 0 || scroll.ViewportHeight <= 0) return;
            double x = scroll.HorizontalOffset, y = scroll.VerticalOffset;
            first = Math.Clamp((int)(x / width) - 1, 0, fields.Length);
            end = Math.Min(fields.Length, (int)Math.Ceiling((x + scroll.ViewportWidth) / width) + 1);
            int top = Math.Max(0, (int)(y / Height) - 1);
            int bottom = Math.Min(sources.Length, (int)Math.Ceiling((y + scroll.ViewportHeight) / Height) + 1);

            // Keep the fixed headings and row numbers clipped separately from the scrollable cells.
            foreach (int column in headings.Keys.Where(c => c < first || c >= end).ToArray())
            {
                headers.Children.Remove(headings[column]);
                headings.Remove(column);
            }
            foreach (int row in labels.Keys.Where(r => r < top || r >= bottom).ToArray())
            {
                numbers.Children.Remove(labels[row]);
                labels.Remove(row);
            }
            foreach (int id in cells.Keys.ToArray())
            {
                int r = id / fields.Length, c = id % fields.Length;
                if (r >= top && r < bottom && c >= first && c < end) continue;
                var button = cells[id];
                cells.Remove(id);
                body.Children.Remove(button);
                recycled.Push(button);
            }
            if (first >= end || top >= bottom) return;
            int tabStop = active / fields.Length >= top && active / fields.Length < bottom &&
                active % fields.Length >= first && active % fields.Length < end ? active : top * fields.Length + first;
            for (int column = first; column < end; column++)
            {
                int field = fields[column];
                if (!headings.TryGetValue(column, out var heading))
                {
                    string title = (owner.applied.sort == field ? (owner.applied.descending ? "↓ " : "↑ ") : "") + owner.names[field];
                    heading = owner.ActionButton(title, () => owner.SortBy(field));
                    heading.Content = RustyUi.Cell(title, numeric[column]);
                    heading.Padding = new Thickness(7, 2, 7, 2);
                    heading.Height = 34;
                    heading.HorizontalContentAlignment = HorizontalAlignment.Stretch;
                    heading.ContextFlyout = owner.FieldMenu(field);
                    AutomationProperties.SetName(heading, $"{title}. Sort or open field menu.");
                    ToolTipService.SetToolTip(heading, $"{title} · {owner.tableInfo.GetProperty("fields")[field].GetProperty("kind")}\nSelect to sort. Right-click for options.");
                    headers.Children.Add(heading);
                    headings[column] = heading;
                }
                heading.Width = width - 2;
                Canvas.SetLeft(heading, column * width - x);
                values.TryGetValue(field, out var data);
                for (int row = top; row < bottom; row++)
                {
                    if (column == first)
                    {
                        if (!labels.TryGetValue(row, out var label))
                        {
                            labels[row] = label = RustyUi.Cell(sources[row].ToString(), true, true);
                            label.Width = 76;
                            numbers.Children.Add(label);
                        }
                        Canvas.SetTop(label, row * Height + 7 - y);
                    }
                    int id = row * fields.Length + column;
                    bool added = !cells.TryGetValue(id, out var cell);
                    if (cell == null)
                    {
                        cells[id] = cell = recycled.TryPop(out var pooled) ? pooled : NewCell();
                        cell.Tag = id;
                        Canvas.SetTop(cell, row * Height);
                        body.Children.Add(cell);
                    }
                    if (added || updateValues)
                    {
                        string text = data?[row] ?? "…";
                        var value = (TextBlock)cell.Content;
                        value.Text = text;
                        value.TextAlignment = numeric[column] ? TextAlignment.Right : TextAlignment.Left;
                        AutomationProperties.SetName(cell, $"Source row {sources[row]}, {owner.names[field]}: {text}");
                        ToolTipService.SetToolTip(cell, text);
                    }
                    cell.IsTabStop = id == tabStop;
                    cell.Width = width - 2;
                    Canvas.SetLeft(cell, column * width);
                }
            }
            if (focusWhenVisible is int pending && cells.ContainsKey(pending))
            {
                focusWhenVisible = null;
                scroll.DispatcherQueue.TryEnqueue(() =>
                {
                    if (owner.viewport == this && active == pending && owner.hostIndex == 1 &&
                        cells.TryGetValue(pending, out var cell)) cell.Focus(FocusState.Keyboard);
                });
            }
            FetchColumns();
        }

        private async void FetchColumns()
        {
            if (fetching || owner.busy || owner.hostClosing) return;
            fetching = true;
            try
            {
                await owner.GuardAsync(async () =>
                {
                    while (owner.viewport == this && first < end && !owner.busy && !owner.hostClosing)
                    {
                        var missing = fields[first..end].Where(f => !values.ContainsKey(f)).Take(64).ToArray();
                        if (missing.Length == 0) break;
                        var result = await owner.CallAsync(new { op = "columns", revision, offset, fields = missing });
                        if (owner.viewport != this) return;
                        int i = 0;
                        foreach (var column in result.EnumerateArray())
                            values[missing[i++]] = column.EnumerateArray().Select(c => c.ToString()).ToArray();
                        Refresh(true);
                    }
                });
            }
            finally { fetching = false; }
        }
    }
}
