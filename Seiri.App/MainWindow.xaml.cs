using System.Collections.Specialized;
using System.Runtime.InteropServices;
using Microsoft.UI;
using Microsoft.UI.Windowing;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Seiri.Core;
using Seiri.Core.Models;
using Seiri.ViewModels;
using Windows.Graphics;
using Windows.Storage.Pickers;
using Windows.System;
using Windows.UI.Core;
using WinRT.Interop;

namespace Seiri;

public sealed partial class MainWindow : Window
{
    [DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(IntPtr hWnd);

    public ShellViewModel ViewModel { get; }

    public MainWindow(ShellViewModel viewModel)
    {
        ViewModel = viewModel;
        InitializeComponent();

        RootGrid.DataContext = ViewModel;
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(AppTitleBar);
        AppWindow.SetIcon("Assets/AppIcon.ico");
        ApplyCaptionButtons();
        AddAccelerators();
        ViewModel.Libraries.CollectionChanged += OnLibrariesChanged;
        ViewModel.PropertyChanged += OnViewModelPropertyChanged;
        RootGrid.Loaded += OnWindowLoaded;
        AppTitleBar.Loaded += (_, _) => StampPaneToggleAutomation();

        RestorePlacement();
        AppWindow.Changed += OnAppWindowChanged;

        RootGrid.SizeChanged += OnRootSizeChanged;
        GallerySearch.SizeChanged += (_, _) => PositionSuggestPanel();
        AppTitleBar.SizeChanged += (_, _) => PositionSuggestPanel();
        SearchSuggestLayer.SizeChanged += (_, _) => PositionSuggestPanel();
        ViewModel.Gallery.PropertyChanged += OnGalleryPropertyChanged;

        Closed += OnClosed;
    }

    private void OnGalleryPropertyChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(GalleryViewModel.SuggestionsOpen))
        {
            DispatcherQueue.TryEnqueue(PositionSuggestPanel);
        }
    }

    private void PositionSuggestPanel()
    {
        if (SearchSuggestLayer.Visibility != Visibility.Visible || GallerySearch.ActualWidth <= 0)
        {
            return;
        }

        Windows.Foundation.Point origin;
        try
        {
            origin = GallerySearch.TransformToVisual(SearchSuggestLayer)
                .TransformPoint(new Windows.Foundation.Point(0, 0));
        }
        catch (Exception)
        {
            return;
        }

        var width = Math.Max(280, GallerySearch.ActualWidth);
        var maxX = Math.Max(8, SearchSuggestLayer.ActualWidth - width - 8);
        var x = Math.Clamp(origin.X, 8, maxX);

        SearchSuggestPanel.Width = width;
        SearchSuggestPanel.MinWidth = width;
        SearchSuggestPanel.MaxWidth = width;
        SearchSuggestPanel.Margin = new Thickness(x, 4, 0, 0);
    }

    public static Visibility BoolToVis(bool value) =>
        value ? Visibility.Visible : Visibility.Collapsed;

    public static Visibility NotBoolToVis(bool value) =>
        value ? Visibility.Collapsed : Visibility.Visible;

    public static Visibility PreviewVis(bool previewOpen, bool settingsOpen, bool tagsOpen) =>
        previewOpen && !settingsOpen && !tagsOpen ? Visibility.Visible : Visibility.Collapsed;

    public static bool HasText(string? value) => !string.IsNullOrEmpty(value);

    public static Brush NavPill(RailSection current, int item)
    {
        var match = item switch
        {
            0 => RailSection.All,
            1 => RailSection.Favorites,
            2 => RailSection.Tagging,
            3 => RailSection.Tags,
            _ => (RailSection)(-1)
        };

        if (current != match)
        {
            return new SolidColorBrush(Microsoft.UI.Colors.Transparent);
        }

        return Application.Current.Resources.TryGetValue("SubtleFillColorSecondaryBrush", out var brush) && brush is Brush selected
            ? selected
            : new SolidColorBrush(Microsoft.UI.Colors.Transparent);
    }

    public static HorizontalAlignment RailAlign(bool expanded) =>
        expanded ? HorizontalAlignment.Left : HorizontalAlignment.Center;

    private const double PaneInlineMinWidth = 1000;

    private bool _paneSync;
    private bool _paneToggleStamped;
    private int _paneToggleStampTries;

    private void OnWindowLoaded(object sender, RoutedEventArgs e)
    {
        RebuildLibraryNavItems();
        SyncNavSelection();
        SyncContentFrame();
        StampPaneToggleAutomation();
        ApplyPaneMode();
        ApplyCanvasBackground();
        ApplyCaptionButtons();
    }

    private void OnRootSizeChanged(object sender, SizeChangedEventArgs e)
    {
        PositionSuggestPanel();
        ApplyPaneMode();
    }

    public void ApplyCaptionButtons()
    {
        var caption = AppWindow.TitleBar;
        caption.PreferredHeightOption = TitleBarHeightOption.Tall;
        caption.ButtonBackgroundColor = Colors.Transparent;
        caption.ButtonInactiveBackgroundColor = Colors.Transparent;
        var dark = RootGrid.ActualTheme == ElementTheme.Dark
            || (RootGrid.ActualTheme == ElementTheme.Default
                && Application.Current.RequestedTheme == ApplicationTheme.Dark);
        var hover = dark
            ? Windows.UI.Color.FromArgb(0x18, 255, 255, 255)
            : Windows.UI.Color.FromArgb(0x09, 0, 0, 0);
        var pressed = dark
            ? Windows.UI.Color.FromArgb(0x28, 255, 255, 255)
            : Windows.UI.Color.FromArgb(0x12, 0, 0, 0);
        caption.ButtonHoverBackgroundColor = hover;
        caption.ButtonPressedBackgroundColor = pressed;
        caption.ButtonForegroundColor = dark
            ? Windows.UI.Color.FromArgb(255, 255, 255, 255)
            : Windows.UI.Color.FromArgb(255, 32, 32, 32);
        caption.ButtonInactiveForegroundColor = dark
            ? Windows.UI.Color.FromArgb(255, 158, 158, 158)
            : Windows.UI.Color.FromArgb(255, 96, 96, 96);
        caption.ButtonHoverForegroundColor = caption.ButtonForegroundColor;
        caption.ButtonPressedForegroundColor = caption.ButtonForegroundColor;
    }

    public void ApplyCanvasBackground()
    {
        if (CanvasHost is null)
        {
            return;
        }

        var hex = ViewModel.Settings.CanvasBackground?.Trim() ?? "";
        if (hex.Length == 0)
        {
            CanvasHost.Background = (Brush)Application.Current.Resources["LayerFillColorDefaultBrush"];
            return;
        }

        if (!hex.StartsWith('#'))
        {
            hex = "#" + hex;
        }

        try
        {
            var body = hex[1..];
            byte r, g, b;
            if (body.Length == 6)
            {
                r = Convert.ToByte(body[..2], 16);
                g = Convert.ToByte(body[2..4], 16);
                b = Convert.ToByte(body[4..6], 16);
            }
            else
            {
                CanvasHost.Background = (Brush)Application.Current.Resources["LayerFillColorDefaultBrush"];
                return;
            }

            CanvasHost.Background = new SolidColorBrush(Windows.UI.Color.FromArgb(255, r, g, b));
        }
        catch
        {
            CanvasHost.Background = (Brush)Application.Current.Resources["LayerFillColorDefaultBrush"];
        }
    }

    private double WindowWidthDips()
    {
        if (RootGrid.ActualWidth > 1)
        {
            return RootGrid.ActualWidth;
        }

        return AppWindow.Size.Width;
    }

    private void ApplyPaneMode()
    {
        if (NavView is null || _paneSync)
        {
            return;
        }

        var width = WindowWidthDips();
        if (width <= 0)
        {
            return;
        }

        var wide = width >= PaneInlineMinWidth;
        var expanded = ViewModel.RailExpanded;
        var mode = wide && expanded
            ? NavigationViewPaneDisplayMode.Left
            : NavigationViewPaneDisplayMode.LeftCompact;
        var open = expanded;

        if (NavView.PaneDisplayMode == mode && NavView.IsPaneOpen == open)
        {
            return;
        }

        _paneSync = true;
        try
        {
            if (mode == NavigationViewPaneDisplayMode.Left)
            {
                NavView.PaneDisplayMode = NavigationViewPaneDisplayMode.Left;
                NavView.IsPaneOpen = true;
            }
            else
            {
                NavView.IsPaneOpen = open;
                NavView.PaneDisplayMode = NavigationViewPaneDisplayMode.LeftCompact;
            }
        }
        finally
        {
            _paneSync = false;
        }
    }

    private void OnPaneToggleRequested(TitleBar sender, object args)
    {
        ViewModel.Gallery.CloseSuggestions();
        ViewModel.RailExpanded = !ViewModel.RailExpanded;
        ApplyPaneMode();
    }

    private void StampPaneToggleAutomation()
    {
        if (_paneToggleStamped || AppTitleBar is null)
        {
            return;
        }

        AppTitleBar.ApplyTemplate();
        var toggle = AppTitleBar.FindName("PART_PaneToggleButton") as FrameworkElement
            ?? FindNamedDescendant(AppTitleBar, "PART_PaneToggleButton");
        if (toggle is null)
        {
            if (_paneToggleStampTries++ < 8)
            {
                DispatcherQueue.TryEnqueue(StampPaneToggleAutomation);
            }

            return;
        }

        AutomationProperties.SetAutomationId(toggle, "BtnRailToggle");
        AutomationProperties.SetName(toggle, "Navigation");
        _paneToggleStamped = true;
    }

    private static FrameworkElement? FindNamedDescendant(DependencyObject root, string name)
    {
        var count = VisualTreeHelper.GetChildrenCount(root);
        for (var i = 0; i < count; i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is FrameworkElement match && match.Name == name)
            {
                return match;
            }

            var nested = FindNamedDescendant(child, name);
            if (nested is not null)
            {
                return nested;
            }
        }

        return null;
    }

    private void OnViewModelPropertyChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(ShellViewModel.ShowGallery)
            or nameof(ShellViewModel.ShowTagsPage)
            or nameof(ShellViewModel.IsSettingsOpen))
        {
            SyncContentFrame();
        }

        if (e.PropertyName is nameof(ShellViewModel.CurrentSection)
            or nameof(ShellViewModel.CurrentLibraryRoot)
            or nameof(ShellViewModel.IsSettingsOpen))
        {
            SyncNavSelection();
        }
    }

    private bool _rebuildingNav;

    private void OnLibrariesChanged(object? sender, NotifyCollectionChangedEventArgs e) =>
        RebuildLibraryNavItems();

    private void RebuildLibraryNavItems()
    {
        if (_rebuildingNav || NavView is null)
        {
            return;
        }

        _rebuildingNav = true;
        try
        {
            // Deleting the selected folder item fail-fasts NavigationView (0xc000027b).
            // The first five entries are All, Favorites, Tagging, Tags, and the separator.
            if (NavView.SelectedItem is NavigationViewItem selected
                && NavView.MenuItems.IndexOf(selected) >= 5)
            {
                NavView.SelectedItem = null;
            }

            while (NavView.MenuItems.Count > 5)
            {
                NavView.MenuItems.RemoveAt(NavView.MenuItems.Count - 1);
            }

            foreach (var lib in ViewModel.Libraries)
            {
                var item = new NavigationViewItem
                {
                    Content = lib.DisplayName,
                    Tag = lib.RootPath,
                    Icon = new FontIcon { Glyph = "\uE8B7" }
                };
                ToolTipService.SetToolTip(item, lib.RootPath);
                NavView.MenuItems.Add(item);
            }

            SyncNavSelection();
        }
        finally
        {
            _rebuildingNav = false;
        }
    }

    private void SyncNavSelection()
    {
        object? selected = null;
        foreach (var raw in NavView.MenuItems)
        {
            if (raw is not NavigationViewItem item || item.Tag is not string tag)
            {
                continue;
            }

            var match = ViewModel.CurrentSection switch
            {
                RailSection.All => tag == "All",
                RailSection.Favorites => tag == "Favorites",
                RailSection.Tagging => tag == "Tagging",
                RailSection.Tags => tag == "Tags",
                RailSection.Directory => tag.Equals(ViewModel.CurrentLibraryRoot, StringComparison.OrdinalIgnoreCase),
                _ => false
            };
            if (match)
            {
                selected = item;
                break;
            }
        }

        if (selected is not null && !ViewModel.IsSettingsOpen)
        {
            NavView.SelectedItem = selected;
        }
    }

    private void SyncContentFrame()
    {
        var target = ViewModel.IsSettingsOpen
            ? typeof(Views.SettingsPage)
            : ViewModel.ShowTagsPage
                ? typeof(Views.TagsPage)
                : typeof(Views.GalleryPage);
        if (ContentFrame.Content?.GetType() == target)
        {
            return;
        }

        ContentFrame.Navigate(target);
    }

    private void OnNavItemInvoked(NavigationView sender, NavigationViewItemInvokedEventArgs args)
    {
        ViewModel.Gallery.CloseSuggestions();
        if (args.InvokedItemContainer is not NavigationViewItem { Tag: string tag })
        {
            return;
        }

        switch (tag)
        {
            case "All":
                ViewModel.Navigate(RailSection.All, null);
                break;
            case "Favorites":
                ViewModel.Navigate(RailSection.Favorites, null);
                break;
            case "Tagging":
                ViewModel.Navigate(RailSection.Tagging, null);
                break;
            case "Tags":
                ViewModel.Navigate(RailSection.Tags, null);
                break;
            default:
                ViewModel.Navigate(RailSection.Directory, tag);
                break;
        }
    }

    private void OnBackRequested(TitleBar sender, object args)
    {
        ViewModel.Gallery.CloseSuggestions();
        ViewModel.CloseSettingsCommand.Execute(null);
    }

    private void OnSettingsClick(object sender, RoutedEventArgs e)
    {
        ViewModel.Gallery.CloseSuggestions();
        ViewModel.OpenSettingsCommand.Execute(null);
    }

    private void OnSearchDismissPointer(object sender, Microsoft.UI.Xaml.Input.PointerRoutedEventArgs e)
    {
        ViewModel.Gallery.CloseSuggestions();
    }

    private void OnSuggestPanelPointer(object sender, Microsoft.UI.Xaml.Input.PointerRoutedEventArgs e)
    {
        GallerySearch.CancelPendingDismiss();
    }

    private async void OnSearchSuggestionClick(object sender, ItemClickEventArgs e)
    {
        if (e.ClickedItem is not SearchSuggestion suggestion)
        {
            return;
        }

        GallerySearch.CancelPendingDismiss();
        try
        {
            await ViewModel.Gallery.ApplySuggestionAsync(suggestion);
        }
        catch (Exception ex)
        {
            AppLog.Error("search suggestion", ex);
        }
        if (suggestion.Kind == "prefix")
        {
            GallerySearch.FocusQuery();
        }
    }

    private async void OnAddFolderClick(object sender, RoutedEventArgs e)
    {
        var picker = new FolderPicker();
        picker.FileTypeFilter.Add("*");
        picker.SuggestedStartLocation = PickerLocationId.PicturesLibrary;
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(this));
        var folder = await picker.PickSingleFolderAsync();
        if (folder is null)
        {
            return;
        }

        try
        {
            await ViewModel.AddLibraryAsync(folder.Path);
        }
        catch (Exception ex)
        {
            ViewModel.ErrorMessage = ex.Message;
        }
    }

    private void AddAccelerators()
    {
        RootGrid.PreviewKeyDown += OnRootPreviewKeyDown;
    }

    private static bool KeyIsDown(VirtualKey key) =>
        InputKeyboardSource.GetKeyStateForCurrentThread(key).HasFlag(CoreVirtualKeyStates.Down);

    private bool FocusedInTextInput()
    {
        if (FocusManager.GetFocusedElement(RootGrid.XamlRoot) is not DependencyObject focused)
        {
            return false;
        }

        for (DependencyObject? node = focused; node is not null; node = VisualTreeHelper.GetParent(node))
        {
            if (node is TextBox or AutoSuggestBox)
            {
                return true;
            }
        }

        return false;
    }

    private async void OnRootPreviewKeyDown(object sender, KeyRoutedEventArgs e)
    {
        var ctrl = KeyIsDown(VirtualKey.Control);
        var typing = FocusedInTextInput();

        if (ctrl && e.Key == VirtualKey.F)
        {
            GallerySearch.FocusQuery();
            e.Handled = true;
            return;
        }

        if (e.Key == VirtualKey.F5)
        {
            AppLog.Run(() => ViewModel.RescanAsync(), "F5 rescan");
            e.Handled = true;
            return;
        }

        if (ctrl && e.Key == VirtualKey.I)
        {
            ViewModel.TogglePreviewCommand.Execute(null);
            e.Handled = true;
            return;
        }

        if (ctrl && e.Key == (VirtualKey)0xBC)
        {
            ViewModel.OpenSettingsCommand.Execute(null);
            e.Handled = true;
            return;
        }

        if (ctrl && e.Key == VirtualKey.A && !typing)
        {
            ViewModel.Gallery.SelectAllCommand.Execute(null);
            e.Handled = true;
            return;
        }

        if (ctrl && e.Key == VirtualKey.D && !typing)
        {
            ViewModel.Gallery.ToggleFavoriteCommand.Execute(null);
            e.Handled = true;
            return;
        }

        if (e.Key != VirtualKey.Escape)
        {
            return;
        }

        if (ViewModel.Gallery.SuggestionsOpen)
        {
            ViewModel.Gallery.CloseSuggestions();
            e.Handled = true;
            return;
        }

        if (ViewModel.Gallery.IsSelectMode)
        {
            ViewModel.Gallery.SelectNoneCommand.Execute(null);
            e.Handled = true;
            return;
        }

        if (!string.IsNullOrWhiteSpace(ViewModel.Gallery.SearchText))
        {
            await ViewModel.Gallery.ClearSearchCommand.ExecuteAsync(null);
            e.Handled = true;
            return;
        }

        if (ViewModel.IsSettingsOpen)
        {
            ViewModel.CloseSettingsCommand.Execute(null);
            e.Handled = true;
        }
    }

    private void RestorePlacement()
    {
        var settings = ViewModel.Settings;
        if (settings.WindowFullScreen)
        {
            AppWindow.SetPresenter(AppWindowPresenterKind.FullScreen);
            return;
        }

        var hwnd = WindowNative.GetWindowHandle(this);
        var scale = Math.Max(1.0, GetDpiForWindow(hwnd) / 96.0);
        var width = Math.Max(640, (int)(settings.WindowWidth * scale));
        var height = Math.Max(480, (int)(settings.WindowHeight * scale));
        var hasPos = settings.WindowX != int.MinValue && settings.WindowY != int.MinValue;
        var point = hasPos
            ? new PointInt32(settings.WindowX, settings.WindowY)
            : AppWindow.Position;
        var display = DisplayArea.GetFromPoint(point, DisplayAreaFallback.Primary);
        var work = display.WorkArea;
        width = Math.Min(width, work.Width);
        height = Math.Min(height, work.Height);
        if (hasPos)
        {
            var x = Math.Clamp(settings.WindowX, work.X, work.X + Math.Max(0, work.Width - 80));
            var y = Math.Clamp(settings.WindowY, work.Y, work.Y + Math.Max(0, work.Height - 80));
            AppWindow.Move(new PointInt32(x, y));
        }

        AppWindow.Resize(new SizeInt32(width, height));
        if (settings.WindowMaximized && AppWindow.Presenter is OverlappedPresenter overlapped)
        {
            overlapped.Maximize();
        }
    }

    private void OnAppWindowChanged(AppWindow sender, AppWindowChangedEventArgs args)
    {
        if (!args.DidPositionChange && !args.DidSizeChange && !args.DidPresenterChange)
        {
            return;
        }

        CapturePlacement();
    }

    private void CapturePlacement()
    {
        var settings = ViewModel.Settings;
        settings.WindowFullScreen = AppWindow.Presenter?.Kind == AppWindowPresenterKind.FullScreen;
        var overlapped = AppWindow.Presenter as OverlappedPresenter;
        settings.WindowMaximized = overlapped?.State == OverlappedPresenterState.Maximized;
        if (settings.WindowFullScreen || settings.WindowMaximized)
        {
            return;
        }

        var hwnd = WindowNative.GetWindowHandle(this);
        var scale = Math.Max(1.0, GetDpiForWindow(hwnd) / 96.0);
        settings.WindowX = AppWindow.Position.X;
        settings.WindowY = AppWindow.Position.Y;
        settings.WindowWidth = Math.Max(640, (int)Math.Round(AppWindow.Size.Width / scale));
        settings.WindowHeight = Math.Max(480, (int)Math.Round(AppWindow.Size.Height / scale));
    }

    private void OnClosed(object sender, WindowEventArgs args)
    {
        ViewModel.Libraries.CollectionChanged -= OnLibrariesChanged;
        ViewModel.PropertyChanged -= OnViewModelPropertyChanged;
        CapturePlacement();
        ViewModel.PersistSettings();
    }

    private void OnUpdateBannerClosed(InfoBar sender, object args) =>
        ViewModel.DismissUpdateBannerCommand.Execute(null);
}
