using System.Diagnostics;
using System.Text.Json;
using Microsoft.Data.Sqlite;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Seiri.Core;
using Seiri.Core.Models;
using Seiri.ViewModels;
using Windows.Storage.Pickers;
using WinRT.Interop;

namespace Seiri.Views;

public sealed partial class SettingsPage : Page
{
    public ShellViewModel ViewModel => App.Shell;

    public SettingsPage()
    {
        InitializeComponent();
        NavigationCacheMode = Microsoft.UI.Xaml.Navigation.NavigationCacheMode.Required;
        Loaded += (_, _) =>
        {
            var hex = NormalizeHex(ViewModel.Settings.CanvasBackground);
            _canvasCustom = hex is not "" and not "#272727" and not "#191919" and not "#1C1C1C";
            SyncCanvasPicker();
            RefreshBridgeStatus();
            Bindings.Update();
        };
    }

    public bool IsBridgeInstalled => ResolveBridgeExePath() is not null;

    public string AppVersionText => $"Seiri {AppVersion.FromAssembly(typeof(SettingsPage).Assembly)}";

    public string BridgeStatusText { get; private set; } = "Checking Seiri Bridge status…";

    private string? ResolveBridgeExePath()
    {
        var nextToExe = Path.Combine(AppContext.BaseDirectory, "Seiri.Bridge.exe");
        if (File.Exists(nextToExe))
        {
            return nextToExe;
        }

        var inHome = Path.Combine(ViewModel.AppHome.Root, "Seiri.Bridge.exe");
        return File.Exists(inHome) ? inHome : null;
    }

    private void RefreshBridgeStatus()
    {
        var exe = ResolveBridgeExePath();
        if (exe is null)
        {
            BridgeStatusText = "Install Seiri Bridge next to Seiri.exe to pair your phone and accept LAN tagging jobs.";
            return;
        }

        var isRunning = false;
        try
        {
            if (Mutex.TryOpenExisting(@"Local\Seiri.Bridge.SingleInstance", out var existing))
            {
                existing.Dispose();
                isRunning = true;
            }
        }
        catch
        {
        }

        var enabled = false;
        var port = 47821;
        try
        {
            var bridgeJson = Path.Combine(ViewModel.AppHome.Root, "bridge.json");
            if (File.Exists(bridgeJson))
            {
                using var doc = JsonDocument.Parse(File.ReadAllText(bridgeJson));
                if (doc.RootElement.TryGetProperty("enabled", out var en) && en.ValueKind is JsonValueKind.True or JsonValueKind.False)
                {
                    enabled = en.GetBoolean();
                }

                if (doc.RootElement.TryGetProperty("port", out var p) && p.TryGetInt32(out var parsedPort))
                {
                    port = parsedPort;
                }
            }
        }
        catch
        {
        }

        var pairedCount = 0;
        var lastJobText = "no jobs yet";
        try
        {
            var dbPath = Path.Combine(ViewModel.AppHome.Root, "bridge", "bridge.db");
            if (File.Exists(dbPath))
            {
                using var conn = new SqliteConnection(new SqliteConnectionStringBuilder
                {
                    DataSource = dbPath,
                    Mode = SqliteOpenMode.ReadOnly,
                    Pooling = false,
                    DefaultTimeout = 2
                }.ToString());
                conn.Open();

                using (var devCmd = conn.CreateCommand())
                {
                    devCmd.CommandText = "SELECT COUNT(*) FROM devices WHERE revoked_at IS NULL;";
                    pairedCount = Convert.ToInt32(devCmd.ExecuteScalar());
                }

                using (var jobCmd = conn.CreateCommand())
                {
                    jobCmd.CommandText = "SELECT state, COALESCE(album_name, '') FROM jobs ORDER BY created_at DESC LIMIT 1;";
                    using var reader = jobCmd.ExecuteReader();
                    if (reader.Read())
                    {
                        var st = reader.GetString(0);
                        var album = reader.GetString(1);
                        lastJobText = string.IsNullOrEmpty(album) ? $"last job: {st}" : $"last job: {album} ({st})";
                    }
                }
            }
        }
        catch
        {
        }

        var runState = isRunning ? "Running" : "Stopped";
        var listenState = isRunning && enabled ? $"listening on port {port}" : (enabled ? $"enabled (port {port})" : "disabled");
        BridgeStatusText = $"{runState} · {listenState} · {pairedCount} paired phone{(pairedCount == 1 ? "" : "s")} · {lastJobText}";
    }

    private void OnOpenBridgeSettings(object sender, RoutedEventArgs e) => LaunchBridge("--settings");

    private void OnOpenBridge(object sender, RoutedEventArgs e) => LaunchBridge("--show");

    private void LaunchBridge(string flag)
    {
        var exe = ResolveBridgeExePath();
        if (exe is null)
        {
            RefreshBridgeStatus();
            Bindings.Update();
            return;
        }

        try
        {
            var psi = new ProcessStartInfo
            {
                FileName = exe,
                WorkingDirectory = Path.GetDirectoryName(exe) ?? AppContext.BaseDirectory,
                UseShellExecute = false
            };
            psi.ArgumentList.Add(flag);
            psi.ArgumentList.Add("--home");
            psi.ArgumentList.Add(ViewModel.AppHome.Root);
            Process.Start(psi);
            RefreshBridgeStatus();
            Bindings.Update();
        }
        catch (Exception ex)
        {
            AppLog.Error("LaunchBridge", ex);
            ViewModel.ErrorMessage = $"Could not open Seiri Bridge: {ex.Message}";
        }
    }

    public string Theme
    {
        get => ViewModel.Settings.Theme;
        set
        {
            ViewModel.Settings.Theme = value;
            ViewModel.PersistSettings();
        }
    }

    public int ThemeIndex
    {
        get => ViewModel.Settings.Theme switch
        {
            "Light" => 1,
            "Dark" => 2,
            _ => 0
        };
        set => Theme = value switch
        {
            1 => "Light",
            2 => "Dark",
            _ => "System"
        };
    }

    private bool _canvasCustom;
    private bool _canvasPickerSync;

    public bool ShowCustomCanvasPicker => CanvasPresetIndex == 4;

    public int CanvasPresetIndex
    {
        get
        {
            if (_canvasCustom)
            {
                return 4;
            }

            var hex = NormalizeHex(ViewModel.Settings.CanvasBackground);
            return hex switch
            {
                "" => 0,
                "#272727" => 1,
                "#191919" => 2,
                "#1C1C1C" => 3,
                _ => hex.Length == 0 ? 0 : 4
            };
        }
        set
        {
            _canvasCustom = value == 4;
            ViewModel.Settings.CanvasBackground = value switch
            {
                1 => "#272727",
                2 => "#191919",
                3 => "#1C1C1C",
                4 => CustomCanvasHex(),
                _ => ""
            };
            ViewModel.PersistSettings();
            Bindings.Update();
            SyncCanvasPicker();
        }
    }

    private string CustomCanvasHex()
    {
        var current = NormalizeHex(ViewModel.Settings.CanvasBackground);
        if (current is "" or "#272727" or "#191919" or "#1C1C1C")
        {
            return "#2A2A2A";
        }

        return current;
    }

    private void OnCanvasColorChanged(ColorPicker sender, ColorChangedEventArgs args)
    {
        if (_canvasPickerSync)
        {
            return;
        }

        var c = args.NewColor;
        _canvasCustom = true;
        ViewModel.Settings.CanvasBackground = $"#{c.R:X2}{c.G:X2}{c.B:X2}";
        ViewModel.PersistSettings();
        Bindings.Update();
    }

    private void SyncCanvasPicker()
    {
        if (CanvasColorPicker is null)
        {
            return;
        }

        _canvasPickerSync = true;
        try
        {
            if (TryParseHex(ViewModel.Settings.CanvasBackground, out var color))
            {
                CanvasColorPicker.Color = color;
            }
        }
        finally
        {
            _canvasPickerSync = false;
        }
    }

    private static string NormalizeHex(string? value)
    {
        if (string.IsNullOrWhiteSpace(value))
        {
            return "";
        }

        var hex = value.Trim();
        if (!hex.StartsWith('#'))
        {
            hex = "#" + hex;
        }

        return hex.ToUpperInvariant();
    }

    private static bool TryParseHex(string? value, out Windows.UI.Color color)
    {
        color = Windows.UI.Color.FromArgb(255, 39, 39, 39);
        var hex = NormalizeHex(value).TrimStart('#');
        if (hex.Length != 6)
        {
            return false;
        }

        try
        {
            var r = Convert.ToByte(hex[..2], 16);
            var g = Convert.ToByte(hex[2..4], 16);
            var b = Convert.ToByte(hex[4..6], 16);
            color = Windows.UI.Color.FromArgb(255, r, g, b);
            return true;
        }
        catch
        {
            return false;
        }
    }

    public int DensityIndex
    {
        get => ViewModel.Gallery.Density switch
        {
            LayoutDensity.Small => 0,
            LayoutDensity.Large => 2,
            _ => 1
        };
        set
        {
            var density = value switch
            {
                0 => "Small",
                2 => "Large",
                _ => "Medium"
            };
            ViewModel.Gallery.SetDensityCommand.Execute(density);
        }
    }

    public double MaxTags
    {
        get => ViewModel.Settings.MaxTags;
        set
        {
            ViewModel.Settings.MaxTags = (int)Math.Clamp(value, 1, 128);
            ViewModel.PersistSettings();
        }
    }

    public bool HardwareAcceleration
    {
        get => ViewModel.UseHardwareAcceleration;
        set => ViewModel.UseHardwareAcceleration = value;
    }

    public bool SearchAsYouType
    {
        get => ViewModel.Settings.SearchAsYouType;
        set
        {
            ViewModel.Settings.SearchAsYouType = value;
            ViewModel.PersistSettings();
        }
    }

    public int ExecutionIndex
    {
        get => ViewModel.Settings.ExecutionProvider switch
        {
            "GPU" => 1,
            "CPU" => 2,
            _ => 0
        };
        set
        {
            ViewModel.Settings.ExecutionProvider = value switch
            {
                1 => "GPU",
                2 => "CPU",
                _ => "Auto"
            };
            ViewModel.PersistSettings();
        }
    }

    public static Visibility BoolVis(bool value) =>
        value ? Visibility.Visible : Visibility.Collapsed;

    public static bool NotBool(bool value) => !value;

    public static Visibility NotVis(bool value) =>
        value ? Visibility.Collapsed : Visibility.Visible;

    public static Visibility ShowDownload(bool installed, bool downloading) =>
        !installed && !downloading ? Visibility.Visible : Visibility.Collapsed;

    public static Visibility ShowDelete(bool installed, bool downloading) =>
        installed && !downloading ? Visibility.Visible : Visibility.Collapsed;

    public bool UseDanbooruAliases
    {
        get => ViewModel.Settings.UseDanbooruAliases;
        set
        {
            ViewModel.Settings.UseDanbooruAliases = value;
            ViewModel.ApplyAliasSetting();
        }
    }

    private string CustomPreprocess()
    {
        if (CustomPreprocessBox.SelectedItem is ComboBoxItem { Tag: string tag })
        {
            return CustomModelSpec.SanitizePreprocess(tag);
        }

        return "WdV3";
    }

    private async void OnDownloadCustomHf(object sender, RoutedEventArgs e)
    {
        if (!CustomModelSpec.TryParseRepo(HfRepoBox.Text, out var repo))
        {
            ViewModel.ErrorMessage = "Use a Hugging Face repo like org/name.";
            return;
        }

        var preprocess = CustomPreprocess();
        var clip = preprocess.Equals("Clip224", StringComparison.OrdinalIgnoreCase);
        var entry = new ModelCatalogEntry
        {
            Id = CustomModelSpec.IdFromRepo(repo),
            DisplayName = repo,
            Repo = repo,
            License = "Custom",
            Description = clip
                ? "Custom CLIP-style encoder for similar images. Large download."
                : "Custom Hugging Face tagger. Must ship model.onnx and selected_tags.csv on main.",
            Preprocess = preprocess,
            Files = clip
                ? [new ModelFile { Name = "model.onnx" }]
                : [new ModelFile { Name = "model.onnx" }, new ModelFile { Name = "selected_tags.csv" }]
        };

        try
        {
            await ViewModel.AddCustomModelAsync(entry);
            var card = ViewModel.Models.FirstOrDefault(m => m.Entry.Id == entry.Id);
            if (card is not null)
            {
                await card.DownloadCommand.ExecuteAsync(null);
            }
        }
        catch (Exception ex)
        {
            AppLog.Error("DownloadCustomHf", ex);
            ViewModel.ErrorMessage = ex.Message;
        }
    }

    private async void OnInstallLocalModel(object sender, RoutedEventArgs e)
    {
        var onnxPicker = new FileOpenPicker();
        onnxPicker.FileTypeFilter.Add(".onnx");
        InitializeWithWindow.Initialize(onnxPicker, WindowNative.GetWindowHandle(App.Window));
        var onnx = await onnxPicker.PickSingleFileAsync();
        if (onnx is null)
        {
            return;
        }

        var preprocess = CustomPreprocess();
        string? csvPath = null;
        if (!preprocess.Equals("Clip224", StringComparison.OrdinalIgnoreCase))
        {
            var csvPicker = new FileOpenPicker();
            csvPicker.FileTypeFilter.Add(".csv");
            InitializeWithWindow.Initialize(csvPicker, WindowNative.GetWindowHandle(App.Window));
            var csv = await csvPicker.PickSingleFileAsync();
            if (csv is null)
            {
                ViewModel.ErrorMessage = "Tagger models need a selected_tags.csv with a name column.";
                return;
            }

            csvPath = csv.Path;
        }

        var entry = new ModelCatalogEntry
        {
            Id = CustomModelSpec.IdFromFile(onnx.Path),
            DisplayName = Path.GetFileNameWithoutExtension(onnx.Path),
            Repo = "local",
            License = "Custom",
            Description = preprocess.Equals("Clip224", StringComparison.OrdinalIgnoreCase)
                ? "Local CLIP-style encoder for similar images."
                : "Local ONNX tagger with selected_tags.csv.",
            Preprocess = preprocess,
            Files = csvPath is null
                ? [new ModelFile { Name = "model.onnx" }]
                : [new ModelFile { Name = "model.onnx" }, new ModelFile { Name = "selected_tags.csv" }]
        };

        try
        {
            await ViewModel.Downloader.InstallLocalAsync(entry, onnx.Path, csvPath);
            await ViewModel.AddCustomModelAsync(entry);
            var card = ViewModel.Models.FirstOrDefault(m => m.Entry.Id == entry.Id);
            card?.RefreshInstalled();
            if (card is not null && !card.IsEnabled && !preprocess.Equals("Clip224", StringComparison.OrdinalIgnoreCase))
            {
                card.IsEnabled = true;
            }
        }
        catch (Exception ex)
        {
            ViewModel.ErrorMessage = ex.Message;
        }
    }

    private async void OnDownloadAliases(object sender, RoutedEventArgs e)
    {
        try
        {
            await ViewModel.DownloadAliasesAsync();
        }
        catch (Exception ex)
        {
            AppLog.Error("DownloadAliases", ex);
            ViewModel.ErrorMessage = ex.Message;
        }
    }

    private async void OnAddFolder(object sender, RoutedEventArgs e)
    {
        var picker = new FolderPicker();
        picker.FileTypeFilter.Add("*");
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(App.Window));
        var folder = await picker.PickSingleFolderAsync();
        if (folder is not null)
        {
            try
            {
                await ViewModel.AddLibraryAsync(folder.Path);
            }
            catch (Exception ex)
            {
                ViewModel.ErrorMessage = ex.Message;
            }
        }
    }

    private async void OnRemove(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: string path })
        {
            try
            {
                await ViewModel.RemoveLibraryAsync(path, deleteGenerated: false);
            }
            catch (Exception ex)
            {
                AppLog.Error("RemoveLibrary", ex);
                ViewModel.ErrorMessage = ex.Message;
            }
        }
    }

    private async void OnRescan(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: string path })
        {
            try
            {
                await ViewModel.RescanAsync(path);
            }
            catch (Exception ex)
            {
                AppLog.Error("Rescan library", ex);
                ViewModel.ErrorMessage = ex.Message;
            }
        }
    }
}
