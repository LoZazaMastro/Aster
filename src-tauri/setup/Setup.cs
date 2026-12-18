using System;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Threading;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Forms = System.Windows.Forms;

[assembly: AssemblyTitle("Aster Setup")]
[assembly: AssemblyCompany("LoZazaMastro")]
[assembly: AssemblyProduct("Aster")]

namespace Aster.Setup {
  internal static class Program {
    internal static readonly Assembly Assembly = typeof(Program).Assembly;
    internal static string Version { get { return Assembly.GetName().Version.ToString(3); } }

    internal static string Folder(string raw) {
      if (String.IsNullOrWhiteSpace(raw) || raw.Length < 3 || raw[1] != ':' ||
          raw[2] != '\\' || raw.IndexOfAny(new[] { '"', '\n', '\r' }) >= 0)
        throw new ArgumentException(Lang.Get("InvalidFolder"));
      var result = Path.GetFullPath(raw).TrimEnd('\\');
      if (result.Length < 3) throw new ArgumentException(Lang.Get("RootFolder"));
      return result;
    }

    private static string PreviousFolder() {
      try {
        using (var key = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\LoZazaMastro\Aster")) {
          if (key != null) {
            string saved = (key.GetValue("InstallDir") ?? key.GetValue("")) as string;
            if (!String.IsNullOrEmpty(saved)) {
              string location = Folder(saved);
              if (File.Exists(Path.Combine(location, "aster.exe"))) return location;
            }
          }
        }
      } catch (ArgumentException) { } catch (IOException) { } catch (UnauthorizedAccessException) { }
      return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "Aster");
    }

    internal static string Options(string folder, bool desktop, bool start) {
      string remove = !desktop && !start ? "AsterDesktop,AsterStartMenu" :
                      !desktop ? "AsterDesktop" : !start ? "AsterStartMenu" : "";
      return "REBOOT=ReallySuppress ASTER_INSTALL_DIR=\"" + Folder(folder) + "\" ADDLOCAL=ALL" +
             (remove.Length == 0 ? "" : " REMOVE=" + remove);
    }

    internal static bool Verified(Stream package) {
      return VerifiedFile(package, "package.sha256");
    }

    internal static bool VerifiedFile(Stream package, string digest) {
      using (var sha = SHA256.Create())
      using (var expected = new StreamReader(Assembly.GetManifestResourceStream(digest))) {
        string actual = BitConverter.ToString(sha.ComputeHash(package)).Replace("-", "");
        return actual.Equals(expected.ReadToEnd().Trim(), StringComparison.OrdinalIgnoreCase);
      }
    }

    /// <summary>What the elevated copy returns when Aster should start once the setup closes: the first copy,
    /// which runs as the user and not as administrator, starts it.</summary>
    internal const int LaunchAfterExit = 0x20004153;
    internal const int FinishInParent = 0x20004154;

    internal static string Decode(string value) { return Encoding.UTF8.GetString(Convert.FromBase64String(value)); }
    internal static string Encode(string value) { return Convert.ToBase64String(Encoding.UTF8.GetBytes(value)); }

    /// <summary>Setup and uninstall speak English whatever the language of Windows: numbers, percentages and the
    /// messages .NET and Windows put in errors, on every thread.</summary>
    internal static readonly CultureInfo English = CultureInfo.GetCultureInfo("en-US");

    internal static void SpeakEnglish() {
      Thread.CurrentThread.CurrentCulture = English;
      Thread.CurrentThread.CurrentUICulture = English;
      try { Native.SetThreadUILanguage(0x0409); } catch (Exception) { }
    }

    [STAThread]
    private static int Main(string[] args) {
      // Paths longer than 260 characters (deep browser caches in Aster's folder) are deleted too.
      AppContext.SetSwitch("Switch.System.IO.UseLegacyPathHandling", false);
      AppContext.SetSwitch("Switch.System.IO.BlockLongPaths", false);
      CultureInfo.DefaultThreadCurrentCulture = English;
      CultureInfo.DefaultThreadCurrentUICulture = English;
      SpeakEnglish();
      bool removing = false;
      try {
        if (args.Length == 1 && args[0] == "--verify-package") {
          using (var stream = Assembly.GetManifestResourceStream("Aster.msi"))
          using (var transform = Assembly.GetManifestResourceStream("AsterOptions.mst"))
            return Verified(stream) && VerifiedFile(transform, "options.sha256") ? 0 : 1;
        }
        // Started elevated by Aster's own updater (aster_update.rs): no window, progress in the file named.
        if (args.Length == 2 && args[0] == "--update") return ApplyUpdate(Decode(args[1]));
        bool apply = args.Length == 8 && args[0] == "--apply-accepted";
        // Windows Settings → Apps → Uninstall starts this copy with /uninstall (Registration below).
        bool uninstall = args.Length == 1 && (args[0].Equals("/uninstall", StringComparison.OrdinalIgnoreCase) ||
          args[0].Equals("--uninstall", StringComparison.OrdinalIgnoreCase));
        bool remove = (args.Length == 6 || args.Length == 7) && args[0] == "--remove";
        removing = uninstall || remove;
        if (args.Length != 0 && !apply && !uninstall && !remove) return 2;
        string handOff = null;
        if (apply || (remove && args.Length == 7)) {
          Guid request;
          if (!Guid.TryParseExact(args[args.Length - 1], "N", out request)) return 2;
          handOff = SetupWindow.HandOffPrefix + request.ToString("N");
        }
        var app = new Application();
        SetupWindow setup;
        if (uninstall || remove) {
          var removal = remove ? new Removal(args[1] == "1", Decode(args[2]), Decode(args[3])) : Removal.ForCurrentUser(true);
          setup = new SetupWindow(Registration.InstallLocation() ?? PreviousFolder(), true, true, false, remove, remove ? Place(args[4], args[5]) : null, removal, handOff);
        } else {
          string folder = apply ? Folder(Decode(args[1])) : PreviousFolder();
          setup = new SetupWindow(folder, !apply || args[2] == "1", !apply || args[3] == "1", !apply || args[4] == "1", apply, apply ? Place(args[5], args[6]) : null, null, handOff);
        }
        if (apply || remove) {
          if (!Elevated()) return 5;
          setup.Window.ContentRendered += delegate { setup.Begin(); };
        }
        app.Run(setup.Window);
        if (setup.LaunchRequested) {
          // The elevated copy hands the start back to the first one; a setup that was elevated from the start
          // asks Explorer, which starts Aster as the signed-in user.
          if (apply) return LaunchAfterExit;
          Launcher.Start(setup.Executable, Elevated());
        }
        return setup.ExitCode;
      } catch (Exception e) {
        MessageBox.Show(Lang.Describe(e), Lang.Get(removing ? "UninstallWindow" : "Title"), MessageBoxButton.OK, MessageBoxImage.Error);
        return 1;
      }
    }

    [DllImport("msi.dll", CharSet=CharSet.Unicode)] private static extern int MsiQueryFeatureState(string product, string feature);

    /// <summary>Installs this version over the installed one while Aster keeps running: same folder, same shortcuts,
    /// no window. The files Aster holds open are moved aside first (Windows lets a program in use be renamed, not
    /// replaced) and removed at the next restart. Progress, 0 to 100, goes to <paramref name="progressFile"/>.</summary>
    private static int ApplyUpdate(string progressFile) {
      if (!Elevated()) return 5;
      try {
        string folder = Registration.InstallLocation() ?? PreviousFolder();
        bool desktop = true, start = true;
        var products = Package.Installed();
        if (products.Count > 0) {
          // INSTALLSTATE_LOCAL: the shortcut is there now.
          desktop = MsiQueryFeatureState(products[0], "AsterDesktop") == 3;
          start = MsiQueryFeatureState(products[0], "AsterStartMenu") == 3;
        }
        MoveAsideFilesInUse(folder);
        uint result = Package.Install(Options(folder, desktop, start) + " MSIRESTARTMANAGERCONTROL=Disable",
          delegate { return false; },
          delegate(int percent) {
            if (percent < 0) return;
            try { File.WriteAllText(progressFile, percent.ToString(English)); } catch (Exception) { }
          });
        if (result == 0 || result == 3010) {
          try { Registration.Register(folder); } catch (Exception) { }
        }
        return (int)result;
      } catch (Exception) { return 1603; }
    }

    private static void MoveAsideFilesInUse(string folder) {
      if (!Directory.Exists(folder)) return;
      foreach (string file in Directory.GetFiles(folder, "*", SearchOption.AllDirectories)) {
        if (file.EndsWith(".aster-old", StringComparison.OrdinalIgnoreCase)) {
          try { File.Delete(file); } catch (Exception) { }
          continue;
        }
        string extension = Path.GetExtension(file);
        if (!extension.Equals(".exe", StringComparison.OrdinalIgnoreCase) && !extension.Equals(".dll", StringComparison.OrdinalIgnoreCase)) continue;
        try { using (new FileStream(file, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) { } continue; }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { continue; }
        string aside = file + "." + Guid.NewGuid().ToString("N").Substring(0, 8) + ".aster-old";
        try {
          File.Move(file, aside);
          Native.MoveFileEx(aside, null, Native.DelayUntilReboot);
        } catch (Exception) { }
      }
    }

    // Where the first copy's window is, so the elevated one opens over it.
    private static Point? Place(string left, string top) {
      int x, y;
      if (Int32.TryParse(left, NumberStyles.Integer, English, out x) && Int32.TryParse(top, NumberStyles.Integer, English, out y)) return new Point(x, y);
      return null;
    }

    internal static bool Elevated() {
      using (var user = WindowsIdentity.GetCurrent())
        return new WindowsPrincipal(user).IsInRole(WindowsBuiltInRole.Administrator);
    }
  }

  internal sealed class SetupWindow {
    // One thing per page, in order: installing asks where and how to find Aster; uninstalling asks what to keep.
    private enum Stage { Welcome, Terms, Where, Shortcuts, Keep, Result }

    internal readonly Window Window;
    internal int ExitCode = 1602;
    /// <summary>Set when the setup closes after a successful installation with «Start Aster» chosen.</summary>
    internal bool LaunchRequested;
    internal string Executable { get { return Path.Combine(folder, "aster.exe"); } }
    // Null when installing; what to remove when uninstalling.
    private readonly Removal removal;
    private readonly Stage[] steps;
    private bool succeeded, accepted;
    // Windows refused to start the installed Aster (its error number), so nothing offers to open it.
    private int blocked;
    private string folder;
    private bool working, finished, starting;
    private volatile bool cancelled;
    // Interface state only: none of it changes what gets installed.
    private bool confirming, handedOff, released, fading, faded, swapping;
    private bool shownToParent;
    private Stage page = Stage.Welcome;
    private readonly bool motion = SystemParameters.ClientAreaAnimation;
    private readonly System.Collections.Generic.Queue<Action> pending = new System.Collections.Generic.Queue<Action>();
    private readonly System.Collections.Generic.List<Action> settled = new System.Collections.Generic.List<Action>();
    private readonly Mascot eye;
    // What Aster says for the page it is on, and what the bubble shows now (a joke after a poke, for a moment).
    private string line, bubble;
    private int bubbleTurn, pokes, milestone;
    private DispatcherTimer afterPoke;
    private bool receivedProgress;
    private T Get<T>(string name) where T: class { return (T)Window.FindName(name); }

    /// <summary>The name both copies of the setup know: the elevated one signals it once its window is on screen.</summary>
    internal const string HandOffPrefix = @"Local\AsterSetupHandOff-";

    internal SetupWindow(string initial, bool desktop, bool start, bool launch, bool elevated, Point? at, Removal removal, string handOff = null) {
      this.removal = removal;
      // Only a live hand-off from the first window can carry its acceptance.
      if (elevated && removal == null) {
        try {
          using (var pending = EventWaitHandle.OpenExisting(handOff)) accepted = !pending.WaitOne(0);
        } catch (Exception) { accepted = false; }
        if (!accepted) elevated = false;
      }
      steps = removal == null ? new[] { Stage.Welcome, Stage.Terms, Stage.Where, Stage.Shortcuts } : new[] { Stage.Welcome, Stage.Keep };
      using (var xaml = Program.Assembly.GetManifestResourceStream("Window.xaml"))
        Window = (Window)XamlReader.Load(xaml);
      BitmapFrame icon;
      using (var image = Program.Assembly.GetManifestResourceStream("setup.ico")) {
        var frames = new IconBitmapDecoder(image, BitmapCreateOptions.PreservePixelFormat, BitmapCacheOption.OnLoad).Frames;
        icon = frames[0];
        foreach (var frame in frames) if (frame.PixelWidth > icon.PixelWidth) icon = frame;
      }
      Window.Icon = icon;
      foreach (var name in new[] { "Root", "Pages", "Bubble" }) Motion.Prepare(Get<UIElement>(name));
      if (at.HasValue) {
        // The elevated copy opens exactly where the first one is, so the window never seems to leave.
        Window.WindowStartupLocation = WindowStartupLocation.Manual;
        Window.Left = at.Value.X; Window.Top = at.Value.Y;
      }

      Window.Title = Lang.Get(removal != null ? "UninstallWindow" : "Title");
      Get<TextBlock>("TitleText").Text = Window.Title;
      Get<TextBlock>("Version").Text = Lang.Format("Version", Program.Version);
      Describe(Get<Button>("MinimizeButton"), Lang.Get("Minimize"));
      Describe(Get<Button>("CloseButton"), Lang.Get("Close"));
      Get<TextBlock>("WelcomeTitle").Text = Text("WelcomeTitle", "UninstallTitle");
      Get<TextBlock>("WelcomeText").Text = Text("WelcomeText", "UninstallText");
      foreach (string key in new[] { "TermsTitle", "TermsUse", "TermsWarranty", "TermsRights" }) Get<TextBlock>(key).Text = Lang.Get(key);
      AutomationProperties.SetName(Get<ScrollViewer>("TermsView"), Lang.Get("TermsTitle"));
      Get<TextBlock>("WhereTitle").Text = Lang.Get("WhereTitle");
      Get<TextBlock>("WhereText").Text = Lang.Get("WhereText");
      Get<TextBlock>("FolderLabel").Text = Lang.Get("FolderLabel");
      Get<Button>("Browse").Content = Lang.Get("Change");
      Get<TextBlock>("ShortcutsTitle").Text = Lang.Get("ShortcutsTitle");
      Get<TextBlock>("ShortcutsText").Text = Lang.Get("ShortcutsText");
      Get<CheckBox>("Desktop").Content = Lang.Get("Desktop");
      Get<CheckBox>("StartMenu").Content = Lang.Get("StartMenu");
      Get<CheckBox>("LaunchNow").Content = Lang.Get("LaunchNow");
      Get<TextBlock>("PermissionNote").Text = Lang.Get("PermissionNote");
      Get<TextBlock>("KeepTitle").Text = Lang.Get("KeepTitle");
      Get<CheckBox>("KeepData").Content = Lang.Get("KeepData");
      Get<TextBlock>("KeepNote").Text = Lang.Get("PermissionNote");
      Get<Button>("Aside").Content = Lang.Get("Back");
      Get<Button>("Cancel").Content = Lang.Get("Cancel");
      if (removal != null) Get<CheckBox>("KeepData").IsChecked = removal.KeepData;
      KeepDataChanged();

      Get<CheckBox>("Desktop").IsChecked = desktop; Get<CheckBox>("StartMenu").IsChecked = start;
      Get<CheckBox>("LaunchNow").IsChecked = launch;
      SetFolder(initial);
      foreach (var name in new[] { "Desktop", "StartMenu", "KeepData", "LaunchNow" }) {
        var toggle = Get<CheckBox>(name);
        Toggle(toggle, false);
        toggle.Checked += delegate { Toggle(toggle, true); KeepDataChanged(); };
        // Collapsed until its page shows: sync its parts again when it appears, in case the template came late.
        toggle.IsVisibleChanged += delegate { if (toggle.IsVisible) Toggle(toggle, false); };
        toggle.Unchecked += delegate { Toggle(toggle, true); KeepDataChanged(); };
      }

      eye = new Mascot(Window, Get<Canvas>("Eye"), Get<UIElement>("Pupil"), Get<UIElement>("LidTop"), Get<UIElement>("LidBottom"),
        Get<UIElement>("LidSmile"), Get<UIElement>("LidSad"), motion);
      if (elevated) {
        // The elevated copy starts where the first one left off: straight on the installation page.
        page = Stage.Result;
        Installing();
      } else Footer();
      // Closing the window after a successful installation counts as «Finish».
      Window.Closed += delegate {
        LaunchRequested = removal == null && succeeded && blocked == 0 && ExitCode == 0 &&
          Get<CheckBox>("LaunchNow").IsChecked == true && File.Exists(Executable);
      };

      MouseButtonEventHandler drag = delegate(object sender, MouseButtonEventArgs e) {
        if (e.ButtonState == MouseButtonState.Pressed) Window.DragMove();
      };
      Get<Border>("TitleBar").MouseLeftButtonDown += drag;
      Get<Grid>("Header").MouseLeftButtonDown += drag;
      // A click on Aster itself, and only there: it shuts its eye as if poked, and has something to say about it.
      Get<UIElement>("Poke").MouseLeftButtonDown += delegate(object sender, MouseButtonEventArgs e) { e.Handled = true; Poked(); };
      Get<Button>("CloseButton").Click += delegate { Window.Close(); };
      Get<Button>("MinimizeButton").Click += delegate { Window.WindowState = WindowState.Minimized; };
      Get<Button>("Cancel").Click += delegate { if (confirming) Stop(); else Window.Close(); };
      Get<Button>("Primary").Click += delegate {
        if (finished) Window.Close(); else if (confirming) Resume();
        else if (swapping || starting || fading) return;
        else if (page == Stage.Terms) { accepted = true; Go(1); }
        else if (Array.IndexOf(steps, page) == steps.Length - 1) Begin(); else Go(1);
      };
      Get<Button>("Aside").Click += delegate { Go(-1); };
      Get<Button>("Browse").Click += delegate {
        if (fading || handedOff) return;
        using (var picker = new Forms.FolderBrowserDialog { SelectedPath = folder, Description = Lang.Get("Picker") }) {
          if (picker.ShowDialog() == Forms.DialogResult.OK) {
            try { SetFolder(Program.Folder(picker.SelectedPath)); }
            catch (ArgumentException ex) { MessageBox.Show(Window, ex.Message, Window.Title); }
          }
        }
      };
      Window.PreviewKeyDown += delegate(object sender, KeyEventArgs e) {
        if (e.Key == Key.Enter && e.IsRepeat && !working) { e.Handled = true; return; }
        if (e.Key != Key.Escape) return;
        e.Handled = true;
        if (confirming) Resume();
        else if (!working && !finished && Array.IndexOf(steps, page) > 0) Go(-1);
        else Window.Close();
      };
      if (motion && !elevated) {
        // The window and the first words fade in; the root fades use BeginAnimation so they cannot depend on anything else.
        Get<UIElement>("Root").Opacity = 0;
        Get<UIElement>("Bubble").Opacity = 0;
      } else if (!elevated) Say(Text("SayWelcome", "SayUninstall"));
      Window.Loaded += delegate {
        if (motion && !elevated) Fade(1, 360, Motion.Out, null);
        Get<Button>(elevated ? "Cancel" : "Primary").Focus();
      };
      Window.ContentRendered += delegate {
        if (elevated) {
          // Tell the first copy this window is on screen: it steps aside only now.
          if (handOff != null) {
            try { using (var shown = EventWaitHandle.OpenExisting(handOff)) shownToParent = shown.Set(); } catch (Exception) { }
            if (removal == null && !shownToParent) {
              accepted = false;
              Show(Stage.Terms); Footer();
              Get<Button>("Primary").Visibility = Visibility.Visible;
              Get<ScrollViewer>("TermsView").Focus();
              Say(Lang.Get("SayTerms"));
            }
          }
          return;
        }
        if (!motion) return;
        eye.Intro(delegate { if (line == null && page == Stage.Welcome) Say(Text("SayWelcome", "SayUninstall")); });
      };
      // Wherever the keyboard goes on the first pages, Aster glances at it.
      Window.AddHandler(UIElement.GotKeyboardFocusEvent, new KeyboardFocusChangedEventHandler(delegate(object sender, KeyboardFocusChangedEventArgs e) {
        var element = e.NewFocus as FrameworkElement;
        if (element != null && !working && !finished && element.IsVisible && IsInPage(element)) eye.Notice(element);
      }), true);
      Window.Closing += delegate(object sender, CancelEventArgs e) {
        // The elevated copy owns the installation now; this window goes away only when that copy exits.
        if (handedOff && !released) { e.Cancel = true; return; }
        if (working) {
          e.Cancel = true;
          if (!cancelled && !confirming) Confirm();
          return;
        }
        // Never a hard cut: the window dissolves, then really closes.
        if (faded || !motion || !Window.IsVisible) { eye.Stop(); return; }
        e.Cancel = true;
        if (fading) return;
        fading = true;
        Get<UIElement>("Root").IsHitTestVisible = false;
        Fade(0, 320, Motion.In, delegate { faded = true; Window.Close(); });
      };
    }

    private void Fade(double to, double ms, IEasingFunction ease, EventHandler done) {
      var animation = new DoubleAnimation(to, new Duration(TimeSpan.FromMilliseconds(ms))) { EasingFunction = ease };
      if (done != null) animation.Completed += done;
      Get<UIElement>("Root").BeginAnimation(UIElement.OpacityProperty, animation);
    }

    private static void Describe(Button button, string text) {
      button.ToolTip = text; AutomationProperties.SetName(button, text);
    }

    private bool IsInPage(DependencyObject element) {
      return Get<Grid>("Pages").IsAncestorOf(element) || Get<Grid>("Footer").IsAncestorOf(element);
    }

    // The same words for both flows, except where installing and uninstalling differ.
    private string Text(string install, string uninstall) { return Lang.Get(removal == null ? install : uninstall); }

    // Under «Keep my data…»: what stays, or what goes.
    private void KeepDataChanged() {
      var info = Get<TextBlock>("KeepDataInfo");
      bool keep = Get<CheckBox>("KeepData").IsChecked == true;
      info.Text = Lang.Get(keep ? "KeepDataOn" : "KeepDataOff");
      info.Foreground = keep ? (Brush)Get<TextBlock>("WelcomeText").Foreground : new SolidColorBrush(Color.FromRgb(0xA3, 0x2A, 0x1C));
    }

    private void SetFolder(string value) {
      folder = value; var text = Get<TextBlock>("Folder"); text.Text = value; text.ToolTip = value;
    }

    // The toggle's parts follow IsChecked: the ink track and the yellow dot fade in, the knob slides.
    private void Toggle(CheckBox toggle, bool animate) {
      toggle.ApplyTemplate();
      var template = toggle.Template;
      if (template == null) return;
      var on = template.FindName("trackOn", toggle) as UIElement;
      var knob = template.FindName("knob", toggle) as UIElement;
      var shade = template.FindName("shade", toggle) as UIElement;
      var dot = template.FindName("dot", toggle) as UIElement;
      if (on == null || knob == null || shade == null || dot == null) return;
      Motion.Prepare(knob);
      bool value = toggle.IsChecked == true;
      double time = animate && motion ? 180 : 0;
      Play(null, Motion.To(on, Motion.Opacity, value ? 1 : 0, time, Motion.Out, Motion.Now),
        Motion.To(shade, Motion.Opacity, value ? 0 : 1, time, Motion.Out, Motion.Now),
        Motion.To(dot, Motion.Opacity, value ? 1 : 0, time, Motion.Out, Motion.Now),
        Motion.To(knob, Motion.X, value ? 16 : 0, time * 1.2, Motion.Settle, Motion.Now));
    }

    private static void Play(EventHandler done, params Timeline[] animations) {
      var board = new Storyboard();
      foreach (var animation in animations) board.Children.Add(animation);
      if (done != null) board.Completed += done;
      board.Begin();
    }

    // Only the page changes: it slides out the way you are going and the next one slides in after it (130 + 220 ms).
    // The window, the header and the footer stay where they are; the buttons take their new words in between.
    private int heading;
    private void Swap(Action change, Action after) {
      pending.Enqueue(change);
      if (after != null) settled.Add(after);
      if (!motion) { Flush(); return; }
      if (swapping) return;
      swapping = true;
      UIElement pages = Get<UIElement>("Pages");
      int way = heading; heading = 0;
      Play(delegate {
        Flush();
        Play(delegate {
          swapping = false;
          if (pending.Count > 0) Swap(pending.Dequeue(), null);
        }, Motion.To(pages, Motion.Opacity, 1, 220, Motion.Out, 0), Motion.To(pages, Motion.X, 0, 260, Motion.Out, 18 * way));
      }, Motion.To(pages, Motion.Opacity, 0, 130, Motion.In, Motion.Now), Motion.To(pages, Motion.X, -14 * way, 130, Motion.In, Motion.Now));
    }

    private void Flush() {
      while (pending.Count > 0) pending.Dequeue()();
      var after = settled.ToArray(); settled.Clear();
      foreach (var action in after) action();
    }

    private void Show(Stage next) {
      page = next;
      foreach (Stage stage in Enum.GetValues(typeof(Stage)))
        Get<StackPanel>(stage.ToString()).Visibility = stage == next ? Visibility.Visible : Visibility.Collapsed;
    }

    // The footer of a question page: «Back» from the second one on, and what the main button does next.
    private void Footer() {
      int at = Array.IndexOf(steps, page);
      bool last = at == steps.Length - 1;
      Get<Button>("Aside").Visibility = at > 0 ? Visibility.Visible : Visibility.Hidden;
      bool terms = page == Stage.Terms;
      Get<Button>("Cancel").Content = Lang.Get(terms ? "Decline" : "Cancel");
      Get<Button>("Primary").IsDefault = !terms;
      Get<Button>("Primary").Content = Lang.Get(terms ? "Accept" : !last ? "Next" : removal == null ? "Install" : "Uninstall");
    }

    // One page forward or back.
    private void Go(int way) {
      if (swapping || starting || fading || handedOff || working || finished) return;
      if (page == Stage.Terms && way > 0 && !accepted) return;
      int at = Array.IndexOf(steps, page) + way;
      if (at < 0 || at >= steps.Length) return;
      Stage next = steps[at];
      if (next == Stage.Terms) accepted = false;
      page = next; heading = way;
      Swap(delegate { Show(next); Footer(); }, delegate {
        if (next == Stage.Terms) {
          var terms = Get<ScrollViewer>("TermsView");
          terms.ScrollToTop(); terms.Focus(); return;
        }
        Get<Control>(next == Stage.Where ? "Browse" : next == Stage.Shortcuts ? "Desktop" : next == Stage.Keep ? "KeepData" : "Primary").Focus();
      });
      Say(Lang.Get(next == Stage.Terms ? "SayTerms" : next == Stage.Where ? "SayWhere" : next == Stage.Shortcuts ? "SayShortcuts" : next == Stage.Keep ? "SayKeep" :
        removal == null ? "SayWelcomeBack" : "SayUninstall"));
    }

    // Aster speaks: the bubble fades out, takes the new words, and fades back in from the side of the eye.
    private void Say(string text) {
      line = text;
      if (afterPoke != null) { afterPoke.Stop(); afterPoke = null; }
      Speak(text);
    }

    private void Speak(string text) {
      if (text == bubble) return;
      bubble = text;
      var box = Get<UIElement>("Bubble"); var words = Get<TextBlock>("BubbleText");
      if (!motion) { words.Text = text; box.Opacity = 1; return; }
      int turn = ++bubbleTurn;
      Play(delegate {
        if (turn != bubbleTurn) return;
        words.Text = bubble;
        Play(null, Motion.To(box, Motion.Opacity, 1, 240, Motion.Out, 0), Motion.To(box, Motion.X, 0, 320, Motion.Settle, -10));
      }, Motion.To(box, Motion.Opacity, 0, words.Text.Length == 0 ? 0 : 150, Motion.In, Motion.Now));
    }

    // Poked in the eye: it shuts it, says what it thinks (a little less patient each time), then goes back to what it was saying.
    private void Poked() {
      if (fading) return;
      eye.Poke();
      string[] jokes = { "SayPoke1", "SayPoke2", "SayPoke3", "SayPoke4", "SayPoke5" };
      Speak(Lang.Get(jokes[pokes < jokes.Length ? pokes : 1 + (pokes - 1) % (jokes.Length - 1)]));
      pokes++;
      if (afterPoke != null) afterPoke.Stop();
      var timer = new DispatcherTimer(DispatcherPriority.Normal, Window.Dispatcher) { Interval = TimeSpan.FromMilliseconds(2800) };
      afterPoke = timer;
      timer.Tick += delegate { timer.Stop(); if (afterPoke == timer) { afterPoke = null; if (line != null) Speak(line); } };
      timer.Start();
    }

    // The installation page, before the first progress message.
    private void Installing() {
      Show(Stage.Result);
      Get<TextBlock>("StateTitle").Text = Text("InstallingTitle", "RemovingTitle");
      Get<TextBlock>("StateInfo").Text = Text("InstallingInfo", "RemovingInfo");
      AutomationProperties.SetName(Get<ProgressBar>("Progress"), Text("InstallingTitle", "RemovingTitle"));
      if (!receivedProgress) {
        Get<TextBlock>("Step").Text = Lang.Get(cancelled ? "StepCancelling" : "StepPreparing");
        Get<TextBlock>("Percent").Text = "";
        eye.Track(Get<ProgressBar>("Progress"), Get<UIElement>("BusyHead"));
      }
      Get<Button>("Aside").Visibility = Visibility.Hidden;
      Get<Button>("Primary").Visibility = Visibility.Collapsed;
      Get<Button>("Cancel").Content = Lang.Get("Cancel");
      Say(Text("SayInstalling", "SayRemoving"));
    }

    // Closing while Windows Installer works: ask inside the window, with "continue" as the default.
    private void Confirm() {
      confirming = true;
      Swap(delegate {
        Get<TextBlock>("StateInfo").Text = Text("StopInfo", "RemoveStopInfo");
        Get<Button>("Cancel").Content = Lang.Get("Stop");
        Get<Button>("Primary").Content = Lang.Get("Continue");
        Get<Button>("Primary").Visibility = Visibility.Visible;
      }, delegate { if (confirming) Get<Button>("Primary").Focus(); });
      Say(Text("SayStop", "SayStopRemove"));
      eye.Glance(0, -0.1, 1800);
    }

    private void Resume() {
      if (!confirming) return;
      confirming = false;
      Swap(delegate {
        Get<TextBlock>("StateInfo").Text = Text("InstallingInfo", "RemovingInfo");
        Get<Button>("Cancel").Content = Lang.Get("Cancel");
        Get<Button>("Primary").Visibility = Visibility.Collapsed;
      }, delegate { if (working) Get<Button>("Cancel").Focus(); });
      Say(Text("SayInstalling", "SayRemoving"));
    }

    private void Stop() {
      if (!confirming) return;
      confirming = false;
      cancelled = true;
      Swap(delegate {
        Get<TextBlock>("StateInfo").Text = Text("InstallingInfo", "RemovingInfo");
        Get<TextBlock>("Step").Text = Lang.Get("StepCancelling");
        Get<Button>("Cancel").Content = Lang.Get("Cancel");
        Get<Button>("Cancel").IsEnabled = false;
        Get<Button>("Primary").Visibility = Visibility.Collapsed;
      }, null);
      Say(Lang.Get("SayCancelling"));
    }

    private void Progress(int percent) {
      var progress = Get<ProgressBar>("Progress");
      receivedProgress = true;
      progress.IsIndeterminate = percent < 0;
      eye.Track(progress, Get<UIElement>("BusyHead"));
      Get<TextBlock>("Percent").Text = percent < 0 ? "" : (percent / 100.0).ToString("P0", Program.English);
      if (percent < 0) return;
      if (motion) Play(null, Motion.To(progress, new PropertyPath(RangeBase.ValueProperty), percent, 420, Motion.Out, Motion.Now));
      else progress.Value = percent;
      // A word along the way, once each, unless a question is on screen.
      if (!confirming && !cancelled) {
        if (percent >= 90 && milestone < 2) { milestone = 2; Say(Text("SayAlmost", "SayAlmostRemoved")); }
        else if (percent >= 45 && percent < 90 && milestone < 1) { milestone = 1; Say(Text("SayHalfway", "SayHalfwayRemoved")); }
      }
    }

    internal void Begin() {
      if (working || finished || handedOff || fading || starting || swapping) return;
      if (removal == null && (!accepted || (page != Stage.Shortcuts && page != Stage.Result))) return;
      bool desktop = Get<CheckBox>("Desktop").IsChecked == true, start = Get<CheckBox>("StartMenu").IsChecked == true;
      bool launch = Get<CheckBox>("LaunchNow").IsChecked == true;
      if (removal != null) removal.KeepData = Get<CheckBox>("KeepData").IsChecked == true;
      if (!Program.Elevated()) {
        // Windows keeps delivering input while it asks for permission: a second press must not start a second copy.
        starting = true;
        EventWaitHandle shown = null;
        try {
          // The user's own folders travel with the request: an administrator account that elevates has others.
          string where = " " + ((int)Window.Left).ToString(Program.English) + " " + ((int)Window.Top).ToString(Program.English);
          string request = Guid.NewGuid().ToString("N");
          string arguments = (removal != null ?
            "--remove " + (removal.KeepData ? "1" : "0") + " " + Program.Encode(removal.Local) + " " + Program.Encode(removal.Roaming) :
            "--apply-accepted " + Program.Encode(folder) + " " + (desktop ? "1" : "0") + " " + (start ? "1" : "0") + " " + (launch ? "1" : "0")) + where + " " + request;
          shown = new EventWaitHandle(false, EventResetMode.ManualReset, HandOffPrefix + request);
          var proc = Process.Start(new ProcessStartInfo(Program.Assembly.Location, arguments) {
              Verb = "runas", UseShellExecute = true
            });
          // The elevated copy opens its window exactly over this one, already on the installation page. This one
          // shows the same page meanwhile and steps aside only once the other is on screen: nothing disappears.
          handedOff = true;
          Get<UIElement>("Root").IsHitTestVisible = false;
          page = Stage.Result; heading = 1;
          Swap(Installing, null);
          var signal = shown; shown = null;
          ThreadPool.RegisterWaitForSingleObject(signal, delegate(object _, bool timedOut) {
            Window.Dispatcher.BeginInvoke(new Action(delegate { signal.Dispose(); if (!timedOut && !released) Window.Hide(); }));
          }, null, 8000, true);
          proc.Exited += delegate {
            Window.Dispatcher.BeginInvoke(new Action(delegate {
              ExitCode = proc.ExitCode; proc.Dispose(); released = true;
              if (removal == null && ExitCode == Program.FinishInParent) {
                // Finishing needs no elevation. Return the last step and the launch option to the user's window.
                handedOff = false;
                Get<UIElement>("Root").IsHitTestVisible = true;
                Complete(0, null);
                Window.Show();
                Window.Activate();
                return;
              }
              if (ExitCode == Program.LaunchAfterExit) { ExitCode = 0; Launcher.Start(Executable, false); }
              eye.Stop();
              faded = true;
              Window.Close();
            }));
          };
          proc.EnableRaisingEvents = true;
        } catch (Win32Exception e) { if (e.NativeErrorCode != 1223) MessageBox.Show(Window, Lang.Describe(e), Window.Title); }
        finally { starting = false; if (shown != null) shown.Dispose(); }
        return;
      }
      working = true;
      if (page == Stage.Result) Installing();
      else { page = Stage.Result; heading = 1; Swap(Installing, delegate { Get<Button>("Cancel").Focus(); }); }
      var worker = new Thread(delegate() {
        Program.SpeakEnglish();
        uint result = 1603; string message = null; int refused = 0;
        Action<int> progress = delegate(int percent) {
          Window.Dispatcher.BeginInvoke(new Action(delegate {
            Progress(percent);
            if (!cancelled) Get<TextBlock>("Step").Text = Text("StepInstalling", "StepRemoving");
          }));
        };
        try {
          if (removal != null) {
            result = removal.Run(delegate { return cancelled; }, progress, delegate(string step) {
              Window.Dispatcher.BeginInvoke(new Action(delegate {
                if (step != "StepRemoving") Progress(-1);
                if (!cancelled) Get<TextBlock>("Step").Text = Lang.Get(step);
              }));
            });
          } else {
            result = Package.Install(Program.Options(folder, desktop, start), delegate { return cancelled; }, progress);
            // Windows Settings → Apps lists Aster through this setup, so uninstalling asks what to keep.
            if (result == 0 || result == 3010) {
              try { Registration.Register(folder); }
              catch (Exception ex) { message = Lang.Format("RegisterFailed", Lang.Describe(ex)); }
              // Installed is not the same as able to run: Windows can refuse a program it does not trust.
              if (result == 0) refused = Package.StartCheck(Executable);
            }
          }
        } catch (Exception ex) { message = Lang.Describe(ex); }
        Window.Dispatcher.BeginInvoke(new Action(delegate { blocked = refused; Complete(result, message); }));
      });
      worker.IsBackground = true; worker.Start();
    }

    private void Complete(uint result, string message) {
      bool success = result == 0 || result == 3010;
      working = false; finished = true; ExitCode = (int)result; confirming = false; succeeded = success;
      if (shownToParent && removal == null && result == 0 && blocked == 0 && message == null) {
        ExitCode = Program.FinishInParent;
        Window.Close();
        return;
      }
      string title, info, say;
      if (removal != null) {
        title = Lang.Get(success ? "RemovedTitle" : result == 1602 ? "RemoveCancelledTitle" : "RemoveFailedTitle");
        info = message ?? (!success ? (result == 1602 ? Lang.Get("RemoveCancelledInfo") : Lang.Format("RemoveFailedInfo", result)) :
          removal.Left.Count > 0 ? Lang.Format("RemovedLeft", String.Join(", ", removal.Left.ToArray())) :
          removal.KeepData ? Lang.Get("RemovedKept") : Lang.Get("RemovedAll"));
        if (success && result == 3010) info += " " + Lang.Get("RemovedRestart");
        say = success ? "SayRemoved" : result == 1602 ? "SayRemoveCancelled" : "SayFailed";
      } else if (success && blocked != 0) {
        // Never «all done» when Aster cannot start.
        title = Lang.Get("BlockedTitle");
        info = Lang.Format("BlockedInfo", blocked);
        say = "SayBlocked";
      } else {
        bool opens = result == 0 && Get<CheckBox>("LaunchNow").IsChecked == true;
        title = Lang.Get(success ? "DoneTitle" : result == 1602 ? "CancelledTitle" : "FailedTitle");
        info = message ?? (result == 3010 ? Lang.Get("DoneRestart") :
          success ? Lang.Get(opens ? "DoneOpens" : "DoneInfo") : result == 1602 ? Lang.Get("CancelledInfo") :
          result == 1618 ? Lang.Get("BusyInfo") : Lang.Format("FailedInfo", result));
        say = result == 3010 ? "SayRestart" : success ? "SayDone" : result == 1602 ? "SayCancelled" : "SayFailed";
      }
      bool good = success && blocked == 0;
      Swap(delegate {
        Get<ProgressBar>("Progress").Visibility = Get<Button>("Cancel").Visibility = Visibility.Collapsed;
        Get<Grid>("Meta").Visibility = Visibility.Collapsed;
        Get<TextBlock>("StateTitle").Text = title;
        Get<TextBlock>("StateInfo").Text = info;
        Get<Button>("Primary").Content = Lang.Get(good ? "Finish" : "Close");
        Get<Button>("Primary").Visibility = Visibility.Visible;
      }, delegate { Get<Button>("Primary").Focus(); });
      if (good) eye.Happy(); else if (result == 1602) eye.Calm(); else eye.Sorry();
      Say(Lang.Get(say));
    }
  }

  // Storyboard helpers. Every moving part gets its own TranslateTransform, so nothing animated is frozen or shared.
  internal static class Motion {
    internal static readonly PropertyPath Opacity = new PropertyPath(UIElement.OpacityProperty);
    internal static readonly PropertyPath X = new PropertyPath("(0).(1)", UIElement.RenderTransformProperty, TranslateTransform.XProperty);
    internal static readonly PropertyPath Y = new PropertyPath("(0).(1)", UIElement.RenderTransformProperty, TranslateTransform.YProperty);
    internal static readonly IEasingFunction Out = Freeze(new CubicEase { EasingMode = EasingMode.EaseOut });
    internal static readonly IEasingFunction In = Freeze(new QuadraticEase { EasingMode = EasingMode.EaseIn });
    internal static readonly IEasingFunction Both = Freeze(new SineEase { EasingMode = EasingMode.EaseInOut });
    internal static readonly IEasingFunction Settle = Freeze(new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 0.25 });

    private static IEasingFunction Freeze(EasingFunctionBase ease) { ease.Freeze(); return ease; }

    internal static void Prepare(UIElement element) {
      var current = element.RenderTransform as TranslateTransform;
      if (current == null || current.IsFrozen) element.RenderTransform = new TranslateTransform();
    }

    /// <summary>Start value meaning "from wherever it is now".</summary>
    internal const double Now = double.NaN;

    // A DoubleAnimation for one storyboard, targeting an element (and, through X and Y, its TranslateTransform).
    internal static DoubleAnimation To(DependencyObject target, PropertyPath path, double value, double ms, IEasingFunction ease, double from) {
      var animation = new DoubleAnimation(value, new Duration(TimeSpan.FromMilliseconds(Math.Max(0, ms)))) { EasingFunction = ease };
      if (!double.IsNaN(from)) animation.From = from;
      Storyboard.SetTarget(animation, target);
      Storyboard.SetTargetProperty(animation, path);
      return animation;
    }
  }

  // Aster, the «a» of the wordmark: a yellow pupil in the counter and two ink lids. It never rolls round in a circle:
  // it glances, pauses and blinks.
  internal sealed class Mascot {
    private const double ReachX = 17.5, ReachY = 20, Socket = 68.2;
    private static readonly Point Centre = new Point(53.8, 56);
    private readonly Window window;
    private readonly Canvas eye;
    private readonly UIElement pupil, top, bottom, smile, sad;
    private readonly bool motion;
    private readonly Random random = new Random();
    private DispatcherTimer gaze, blink;
    private int scene;
    private double lidTop, lidBottom;
    private bool sorry, closed, stopped;
    private ProgressBar tracking;
    private TranslateTransform busy;
    private TimeSpan? scanStart;
    // Until then a glance (a focused control, a question) holds the eye; the idle and tracking loops wait for it.
    private DateTime holdUntil;

    internal Mascot(Window window, Canvas eye, UIElement pupil, UIElement top, UIElement bottom, UIElement smile, UIElement sad, bool motion) {
      this.window = window; this.eye = eye; this.pupil = pupil; this.top = top; this.bottom = bottom; this.smile = smile; this.sad = sad;
      this.motion = motion;
      foreach (var part in new[] { pupil, top, bottom, smile, sad }) Motion.Prepare(part);
      Set(smile, Motion.Y, 46); Set(sad, Motion.Y, -64);
      if (motion) { closed = true; Lids(0.5, 0.5, 0); }
    }

    private static void Set(UIElement element, PropertyPath path, double value) {
      var transform = (TranslateTransform)element.RenderTransform;
      transform.SetValue(path == Motion.X ? TranslateTransform.XProperty : TranslateTransform.YProperty, value);
    }

    private void Play(EventHandler done, params Timeline[] animations) {
      var board = new Storyboard();
      foreach (var animation in animations) board.Children.Add(animation);
      if (done != null) board.Completed += done;
      board.Begin();
    }

    private double Time(double ms) { return motion ? ms : 0; }

    // Pupil position in counter units, kept inside the ellipse the counter allows.
    private void Look(double x, double y, double ms, IEasingFunction ease) {
      double k = Math.Sqrt((x / ReachX) * (x / ReachX) + (y / ReachY) * (y / ReachY));
      if (k > 1) { x /= k; y /= k; }
      Play(null, Motion.To(pupil, Motion.X, x, Time(ms), ease, Motion.Now), Motion.To(pupil, Motion.Y, y, Time(ms), ease, Motion.Now));
    }

    // Direction from the pupil to a point of the window, as a look (-1..1 on each axis, on the rim of the reach).
    private bool Toward(Point point, double ms) {
      Point centre;
      try { centre = eye.TranslatePoint(Centre, window); } catch (InvalidOperationException) { return false; }
      double dx = point.X - centre.X, dy = point.Y - centre.Y, length = Math.Sqrt(dx * dx + dy * dy);
      if (length < 1) { Look(0, 0, ms, Motion.Out); return true; }
      Look(dx / length * ReachX * 0.95, dy / length * ReachY * 0.95, ms, Motion.Out);
      return true;
    }

    private bool Toward(UIElement element, double ms) {
      var framework = element as FrameworkElement;
      if (framework == null || !framework.IsVisible) return false;
      try { return Toward(framework.TranslatePoint(new Point(framework.ActualWidth / 2, framework.ActualHeight / 2), window), ms); }
      catch (InvalidOperationException) { return false; }
    }

    private void Lids(double upper, double lower, double ms) {
      lidTop = upper; lidBottom = lower;
      Play(null, Motion.To(top, Motion.Y, upper * Socket, Time(ms), Motion.Out, Motion.Now), Motion.To(bottom, Motion.Y, -lower * Socket, Time(ms), Motion.Out, Motion.Now));
    }

    private void Mood(bool happy, bool down) {
      sorry = down;
      Play(null, Motion.To(smile, Motion.Y, happy ? 0 : 46, Time(happy ? 380 : 220), happy ? Motion.Settle : Motion.In, Motion.Now),
        Motion.To(sad, Motion.Y, down ? 0 : -64, Time(down ? 700 : 220), down ? Motion.Both : Motion.In, Motion.Now));
    }

    // One-shot timers that die with the scene that scheduled them.
    private void After(double ms, Action action) {
      if (stopped) return;
      int token = scene;
      var timer = new DispatcherTimer(DispatcherPriority.Normal, window.Dispatcher) { Interval = TimeSpan.FromMilliseconds(ms) };
      timer.Tick += delegate { timer.Stop(); if (token == scene && !stopped) action(); };
      timer.Start();
    }

    private double Between(double min, double max) { return min + random.NextDouble() * (max - min); }

    private void Scene() {
      scene++;
      if (tracking != null) {
        CompositionTarget.Rendering -= Follow;
        tracking.IsVisibleChanged -= TrackVisibility;
        tracking.SizeChanged -= TrackSize;
        tracking.ValueChanged -= TrackValue;
        tracking = null; busy = null; scanStart = null;
      }
      if (gaze != null) { gaze.Stop(); gaze = null; }
    }

    // A loop for the current scene: the first step after a pause, then each step says how long to wait for the next.
    private void Repeat(double first, Func<double> step) {
      if (!motion || stopped) return;
      var timer = new DispatcherTimer(DispatcherPriority.Normal, window.Dispatcher) { Interval = TimeSpan.FromMilliseconds(first) };
      gaze = timer;
      timer.Tick += delegate {
        if (timer != gaze || stopped) { timer.Stop(); return; }
        timer.Interval = TimeSpan.FromMilliseconds(Math.Max(60, step()));
      };
      timer.Start();
    }

    // Blinks every few seconds, now and then twice; slower when sorry.
    private void Blinking() {
      if (!motion || blink != null) return;
      blink = new DispatcherTimer(DispatcherPriority.Normal, window.Dispatcher) { Interval = TimeSpan.FromMilliseconds(Between(900, 2600)) };
      blink.Tick += delegate {
        if (stopped) { blink.Stop(); return; }
        if (!closed) {
          Blink();
          if (random.NextDouble() < 0.18) After(sorry ? 520 : 300, Blink);
        }
        blink.Interval = TimeSpan.FromMilliseconds(sorry ? Between(3200, 6400) : Between(2400, 6200));
      };
      blink.Start();
    }

    private void Blink() {
      double close = sorry ? 120 : 70, open = sorry ? 300 : 160;
      Play(null, Keys(top, 0.54 * Socket, lidTop * Socket, close, open), Keys(bottom, -0.5 * Socket, -lidBottom * Socket, close, open));
    }

    private static DoubleAnimationUsingKeyFrames Keys(UIElement target, double shut, double rest, double close, double open) {
      var keys = new DoubleAnimationUsingKeyFrames();
      keys.KeyFrames.Add(new EasingDoubleKeyFrame(shut, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(close)), Motion.In));
      keys.KeyFrames.Add(new EasingDoubleKeyFrame(shut, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(close + 30))));
      keys.KeyFrames.Add(new EasingDoubleKeyFrame(rest, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(close + 30 + open)), Motion.Out));
      Storyboard.SetTarget(keys, target);
      Storyboard.SetTargetProperty(keys, Motion.Y);
      return keys;
    }

    // Welcome: the eye opens, looks around the room, finds you, blinks, and says hello.
    internal void Intro(Action hello) {
      Scene();
      if (!motion) return;
      After(420, delegate { closed = false; Lids(0, 0, 200); });
      After(900, delegate { Look(-ReachX * 0.85, -2, 260, Motion.Out); });
      After(1650, delegate { Look(ReachX * 0.8, -ReachY * 0.35, 300, Motion.Out); });
      After(2400, delegate { Look(0, 0, 240, Motion.Out); });
      After(2550, delegate { Blink(); hello(); });
      After(3000, delegate { Blinking(); if (tracking == null) Idle(); });
    }

    // Idle on the first pages: short saccades with pauses, sometimes back to you; a focused control wins for a moment.
    private void Idle() {
      Scene();
      Repeat(400, delegate {
        if (DateTime.Now < holdUntil) return 300;
        if (random.NextDouble() < 0.3) Look(0, 0, 200, Motion.Out);
        else Look(Between(-1, 1) * ReachX, Between(-0.8, 0.8) * ReachY, 200, Motion.Out);
        return Between(700, 2400);
      });
    }

    internal void Notice(FrameworkElement element) {
      if (!motion || closed || stopped) return;
      if (Toward(element, 220)) holdUntil = DateTime.Now.AddMilliseconds(1600);
    }

    // A deliberate look (x, y from -1 to 1) held for a while, whatever the loop of the moment is doing.
    internal void Glance(double x, double y, double ms) {
      if (closed || stopped) return;
      holdUntil = DateTime.Now.AddMilliseconds(ms);
      Look(x * ReachX, y * ReachY, 240, Motion.Out);
    }

    // Only the visible setup owns a render callback. The first window hides during elevation.
    internal void Track(ProgressBar progress, UIElement marker) {
      if (stopped) return;
      if (tracking == progress) {
        if (!motion && progress.IsVisible) AimAtHead(TimeSpan.Zero);
        return;
      }
      Scene(); Mood(false, false); closed = false;
      holdUntil = DateTime.MinValue;
      Lids(0.08, 0, 260); Blinking();
      tracking = progress;
      busy = (TranslateTransform)marker.RenderTransform;
      tracking.IsVisibleChanged += TrackVisibility;
      if (!motion) {
        tracking.SizeChanged += TrackSize;
        tracking.ValueChanged += TrackValue;
      }
      UpdateTracking();
    }

    private void TrackSize(object sender, SizeChangedEventArgs args) { UpdateTracking(); }
    private void TrackValue(object sender, RoutedPropertyChangedEventArgs<double> args) { UpdateTracking(); }

    private void TrackVisibility(object sender, DependencyPropertyChangedEventArgs args) { UpdateTracking(); }

    private void UpdateTracking() {
      CompositionTarget.Rendering -= Follow;
      if (tracking == null || !tracking.IsVisible) return;
      if (motion) CompositionTarget.Rendering += Follow;
      else AimAtHead(TimeSpan.Zero);
    }

    private void Follow(object sender, EventArgs args) {
      if (tracking != null && window.WindowState != WindowState.Minimized)
        AimAtHead(((RenderingEventArgs)args).RenderingTime);
    }

    // Before MSI gives us a total the dot scans, with no fill or invented percentage.
    // Once it does, read the animated value, including intermediate frames and resets.
    private void AimAtHead(TimeSpan clock) {
      if (tracking.ActualWidth <= 0) return;
      double x;
      if (tracking.IsIndeterminate) {
        if (!scanStart.HasValue) scanStart = clock;
        x = tracking.ActualWidth * (motion ? (1 - Math.Cos((clock - scanStart.Value).TotalSeconds * Math.PI / 1.65)) / 2 : 0);
        busy.X = x;
      } else {
        scanStart = null;
        x = tracking.ActualWidth * tracking.Value / 100;
      }
      if (closed || DateTime.Now < holdUntil) return;
      // Both controls share the root even during initial layout, before the native window is shown.
      var root = (UIElement)window.Content;
      var point = tracking.TranslatePoint(new Point(x, tracking.ActualHeight / 2), root);
      var centre = eye.TranslatePoint(Centre, root);
      double dx = point.X - centre.X, dy = point.Y - centre.Y;
      double length = Math.Max(1, Math.Sqrt(dx * dx + dy * dy));
      var offset = (TranslateTransform)pupil.RenderTransform;
      if (offset.HasAnimatedProperties) {
        offset.BeginAnimation(TranslateTransform.XProperty, null);
        offset.BeginAnimation(TranslateTransform.YProperty, null);
      }
      offset.X = dx / length * ReachX * 0.95;
      offset.Y = dy / length * ReachY * 0.95;
    }

    // Poked in the eye: both lids snap shut and the pupil flinches away; a moment later it opens again, warily,
    // and goes back to whatever it was doing. Works in every scene, so it has timers of its own.
    private DispatcherTimer poked;
    internal void Poke() {
      if (stopped) return;
      double upper = lidTop, lower = lidBottom;
      if (poked != null) { poked.Stop(); upper = restTop; lower = restBottom; }
      restTop = upper; restBottom = lower;
      closed = true;
      Play(null, Motion.To(top, Motion.Y, 0.56 * Socket, Time(60), Motion.In, Motion.Now),
        Motion.To(bottom, Motion.Y, -0.5 * Socket, Time(60), Motion.In, Motion.Now));
      holdUntil = DateTime.Now.AddMilliseconds(1900);
      var timer = new DispatcherTimer(DispatcherPriority.Normal, window.Dispatcher) { Interval = TimeSpan.FromMilliseconds(motion ? 900 : 350) };
      poked = timer;
      timer.Tick += delegate {
        timer.Stop();
        if (poked != timer || stopped) return;
        poked = null; closed = false;
        // Half open first, looking at whoever did it; then as it was.
        Lids(Math.Max(upper, 0.3), Math.Max(lower, 0.12), 180);
        Look(0, 2, 200, Motion.Out);
        var settle = new DispatcherTimer(DispatcherPriority.Normal, window.Dispatcher) { Interval = TimeSpan.FromMilliseconds(650) };
        settle.Tick += delegate { settle.Stop(); if (poked == null && !stopped) Lids(upper, lower, 260); };
        settle.Start();
      };
      timer.Start();
    }
    private double restTop, restBottom;

    internal void Happy() {
      Scene(); closed = false;
      Lids(0, 0, 200); Mood(true, false);
      Look(0, -6, 320, Motion.Settle);
      Blinking();
    }

    internal void Sorry() {
      Scene(); closed = false;
      Lids(0, 0.06, 400); Mood(false, true);
      Look(-4, 8, 700, Motion.Both);
      Blinking();
    }

    internal void Calm() {
      Scene(); closed = false;
      Lids(0.22, 0.04, 400); Mood(false, false);
      Look(0, 6, 500, Motion.Both);
      Blinking();
    }

    internal void Stop() {
      stopped = true; Scene();
      if (blink != null) { blink.Stop(); blink = null; }
    }
  }

  // Texts in the six languages of Aster. Setup and uninstall always speak English (index 1); the other
  // columns stay for a future choice.
  internal static class Lang {
    private static readonly int Language = 1;
    private static readonly System.Collections.Generic.Dictionary<string, string[]> Table = new System.Collections.Generic.Dictionary<string, string[]> {
      { "Title", new[] { "Installazione di Aster", "Aster Setup", "Aster-Setup", "Installation d’Aster", "Instalación de Aster", "Установка Aster" } },
      { "Version", new[] { "Versione {0} · Windows 10/11 · x64", "Version {0} · Windows 10/11 · x64", "Version {0} · Windows 10/11 · x64",
        "Version {0} · Windows 10/11 · x64", "Versión {0} · Windows 10/11 · x64", "Версия {0} · Windows 10/11 · x64" } },
      { "Minimize", new[] { "Riduci a icona", "Minimize", "Minimieren", "Réduire", "Minimizar", "Свернуть" } },
      { "Close", new[] { "Chiudi", "Close", "Schließen", "Fermer", "Cerrar", "Закрыть" } },
      { "WelcomeTitle", new[] { "Installa Aster", "Install Aster", "Aster installieren", "Installer Aster", "Instalar Aster", "Установка Aster" } },
      { "WelcomeText", new[] { "Il launcher in stile console per i tuoi giochi su Windows. Bastano tre passaggi.", "The console-style launcher for your games on Windows. It takes three steps.", "Der Launcher im Konsolenstil für deine Spiele unter Windows. Drei Schritte genügen.", "Le lanceur façon console pour vos jeux sous Windows. Trois étapes suffisent.", "El launcher estilo consola para tus juegos en Windows. Son solo tres pasos.", "Лаунчер в стиле консоли для ваших игр на Windows. Всего три шага." } },
      { "TermsTitle", new[] { "Condizioni d’uso", "Terms of use", "Nutzungsbedingungen", "Conditions d’utilisation", "Condiciones de uso", "Условия использования" } },
      { "Accept", new[] { "Accetta", "Accept", "Akzeptieren", "Accepter", "Aceptar", "Принять" } },
      { "Decline", new[] { "Declina", "Decline", "Ablehnen", "Refuser", "Rechazar", "Отклонить" } },
      { "SayTerms", new[] { "Leggi con calma prima di decidere.", "Take your time. I’ll wait here.", "Lies alles in Ruhe durch.", "Prends le temps de lire.", "Lee con calma. Te espero.", "Прочитай всё спокойно. Я подожду." } },
      { "TermsUse", new[] { "La modalità Gaming può cambiare l’avvio di Windows. Fai una copia dei salvataggi e delle impostazioni prima di modificarli. Usa solo contenuti autorizzati e rispetta le regole dei servizi collegati.", "Aster Gaming Mode can change how Windows starts. Back up your saves and settings before making changes. Use content you have permission to use and follow each service's rules.", "Der Gaming-Modus kann den Windows-Start ändern. Sichere vorher Spielstände und Einstellungen. Nutze nur erlaubte Inhalte und beachte die Regeln der Dienste.", "Le mode Jeu peut modifier le démarrage de Windows. Sauvegardez vos parties et réglages avant toute modification. Utilisez des contenus autorisés et respectez les règles des services.", "El modo de juego puede cambiar el inicio de Windows. Haz una copia de tus partidas y ajustes antes de modificarlos. Usa contenido autorizado y respeta las normas de cada servicio.", "Игровой режим может изменить запуск Windows. Сохраните копии настроек и игровых сохранений. Используйте разрешённые материалы и соблюдайте правила сервисов." } },
      { "TermsWarranty", new[] { "Nei limiti di legge, Aster è fornito così com’è, senza garanzie. Gli autori non rispondono di perdite di dati o interruzioni dei servizi dovute al suo uso, salvo dolo, colpa grave o altri casi previsti dalla legge.", "To the extent permitted by law, Aster is provided as is, without warranty. The authors are not liable for data loss or service interruptions caused by its use.", "Soweit gesetzlich zulässig, wird Aster ohne Gewähr bereitgestellt. Die Autoren haften nicht für Datenverlust oder Dienstausfälle, außer bei Vorsatz, grober Fahrlässigkeit oder zwingender gesetzlicher Haftung.", "Dans les limites de la loi, Aster est fourni en l’état, sans garantie. Les auteurs ne répondent pas des pertes de données ou interruptions de service, sauf en cas de faute intentionnelle, de faute lourde ou de responsabilité légale impérative.", "Dentro de los límites legales, Aster se ofrece tal cual, sin garantías. Los autores no responden por pérdidas de datos o interrupciones del servicio, salvo dolo, negligencia grave o responsabilidad legal obligatoria.", "В пределах, допустимых законом, Aster предоставляется как есть, без гарантий. Авторы не отвечают за потерю данных или перебои в работе сервисов, кроме случаев умысла, грубой неосторожности и иных предусмотренных законом случаев." } },
      { "TermsRights", new[] { "Restano salvi i diritti inderogabili e quelli della GNU GPL v3 o successiva. Accetta per continuare oppure declina per uscire senza installare Aster.", "Your statutory rights and your rights under the GNU GPL v3 or later are unaffected.\nAccept to continue or decline to exit without installing Aster.", "Deine gesetzlichen Rechte und die Rechte aus der GNU GPL v3 oder neuer bleiben unberührt. Akzeptiere, um fortzufahren, oder lehne ab, um das Setup zu beenden.", "Vos droits légaux et ceux de la GNU GPL v3 ou ultérieure restent inchangés. Acceptez pour continuer ou refusez pour quitter sans installer Aster.", "Se mantienen tus derechos legales y los de la GNU GPL v3 o posterior. Acepta para continuar o rechaza para salir sin instalar Aster.", "Ваши законные права и права по GNU GPL v3 или более поздней версии сохраняются. Примите условия для продолжения или отклоните для выхода без установки." } },
      { "FolderLabel", new[] { "Cartella di installazione", "Installation folder", "Installationsordner", "Dossier d’installation", "Carpeta de instalación", "Папка установки" } },
      { "Change", new[] { "Cambia", "Change", "Ändern", "Modifier", "Cambiar", "Изменить" } },
      { "Picker", new[] { "Scegli la cartella di installazione di Aster", "Choose the Aster installation folder", "Installationsordner für Aster auswählen",
        "Choisissez le dossier d’installation d’Aster", "Elige la carpeta de instalación de Aster", "Выберите папку для установки Aster" } },
      { "Desktop", new[] { "Crea un collegamento sul desktop", "Create a desktop shortcut", "Verknüpfung auf dem Desktop erstellen",
        "Créer un raccourci sur le Bureau", "Crear un acceso directo en el escritorio", "Создать ярлык на рабочем столе" } },
      { "StartMenu", new[] { "Aggiungi al menu Start", "Add to the Start menu", "Zum Startmenü hinzufügen", "Ajouter au menu Démarrer", "Añadir al menú Inicio", "Добавить в меню «Пуск»" } },
      { "Back", new[] { "Indietro", "Back", "Zurück", "Retour", "Atrás", "Назад" } },
      { "Cancel", new[] { "Annulla", "Cancel", "Abbrechen", "Annuler", "Cancelar", "Отмена" } },
      { "Install", new[] { "Installa", "Install", "Installieren", "Installer", "Instalar", "Установить" } },
      { "Finish", new[] { "Fine", "Finish", "Fertig", "Terminer", "Finalizar", "Готово" } },
      { "Continue", new[] { "Continua", "Continue", "Fortsetzen", "Continuer", "Continuar", "Продолжить" } },
      { "Stop", new[] { "Interrompi", "Stop", "Stoppen", "Arrêter", "Detener", "Остановить" } },
      { "InstallingTitle", new[] { "Installazione in corso", "Installing Aster", "Aster wird installiert", "Installation en cours", "Instalando Aster", "Идёт установка" } },
      { "InstallingInfo", new[] { "Copio i file e preparo i collegamenti. Intanto puoi usare il PC.", "Copying files and setting up shortcuts. You can keep using your PC.", "Dateien werden kopiert und Verknüpfungen eingerichtet. Du kannst den PC weiter nutzen.", "Copie des fichiers et préparation des raccourcis. Vous pouvez continuer à utiliser votre PC.", "Copiando archivos y preparando los accesos directos. Puedes seguir usando el PC.", "Копирую файлы и создаю ярлыки. Компьютером можно пользоваться и дальше." } },
      { "StopInfo", new[] {
        "Se interrompi ora, Windows annulla le modifiche fatte finora.",
        "If you stop now, Windows undoes the changes made so far.",
        "Wenn du jetzt stoppst, macht Windows die bisherigen Änderungen rückgängig.",
        "Si vous arrêtez maintenant, Windows annule les modifications déjà effectuées.",
        "Si te detienes ahora, Windows deshace los cambios realizados hasta el momento.",
        "Если остановить сейчас, Windows отменит уже внесённые изменения." } },
      { "StepPreparing", new[] { "Preparazione dei file", "Preparing files", "Dateien werden vorbereitet", "Préparation des fichiers", "Preparando archivos", "Подготовка файлов" } },
      { "StepInstalling", new[] { "Installazione dei componenti", "Installing components", "Komponenten werden installiert", "Installation des composants", "Instalando componentes", "Установка компонентов" } },
      { "StepCancelling", new[] { "Annullamento…", "Cancelling…", "Wird abgebrochen…", "Annulation…", "Cancelando…", "Отмена…" } },
      { "DoneTitle", new[] { "Installazione completata", "Installation complete", "Installation abgeschlossen", "Installation terminée", "Instalación completada", "Установка завершена" } },
      { "DoneInfo", new[] { "Aster è pronto all’uso.", "Aster is ready to use.", "Aster ist einsatzbereit.", "Aster est prêt à l’emploi.", "Aster está listo para usar.", "Aster готов к работе." } },
      { "DoneRestart", new[] { "Riavvia Windows per completare l’installazione di Aster.", "Restart Windows to finish installing Aster.",
        "Starte Windows neu, um die Installation von Aster abzuschließen.", "Redémarrez Windows pour terminer l’installation d’Aster.",
        "Reinicia Windows para terminar de instalar Aster.", "Перезагрузите Windows, чтобы завершить установку Aster." } },
      { "CancelledTitle", new[] { "Installazione annullata", "Installation cancelled", "Installation abgebrochen", "Installation annulée", "Instalación cancelada", "Установка отменена" } },
      { "CancelledInfo", new[] { "Windows Installer ha annullato l’installazione.", "Windows Installer cancelled the installation.",
        "Windows Installer hat die Installation abgebrochen.", "Windows Installer a annulé l’installation.",
        "Windows Installer canceló la instalación.", "Установщик Windows отменил установку." } },
      { "FailedTitle", new[] { "Installazione non riuscita", "Installation failed", "Installation fehlgeschlagen", "Échec de l’installation", "La instalación falló", "Не удалось установить Aster" } },
      { "FailedInfo", new[] { "Windows Installer non è riuscito a completare l’installazione (errore {0}).",
        "Windows Installer could not complete the installation (error {0}).",
        "Windows Installer konnte die Installation nicht abschließen (Fehler {0}).",
        "Windows Installer n’a pas pu terminer l’installation (erreur {0}).",
        "Windows Installer no pudo completar la instalación (error {0}).",
        "Установщику Windows не удалось завершить установку (ошибка {0})." } },
      { "InvalidFolder", new[] { "Scegli una cartella locale valida.", "Choose a valid local folder.", "Wähle einen gültigen lokalen Ordner.",
        "Choisissez un dossier local valide.", "Elige una carpeta local válida.", "Выберите допустимую локальную папку." } },
      { "RootFolder", new[] { "Scegli una cartella diversa dalla radice dell’unità.", "Choose a folder other than the root of the drive.",
        "Wähle einen anderen Ordner als das Stammverzeichnis des Laufwerks.", "Choisissez un dossier autre que la racine du lecteur.",
        "Elige una carpeta distinta de la raíz de la unidad.", "Выберите папку, а не корень диска." } },
      { "WindowsError", new[] { "Windows ha segnalato un errore ({0}).", "Windows reported an error ({0}).", "Windows hat einen Fehler gemeldet ({0}).",
        "Windows a signalé une erreur ({0}).", "Windows informó de un error ({0}).", "Windows сообщила об ошибке ({0})." } },
      { "PackageInvalid", new[] { "Verifica del pacchetto non riuscita.", "Package verification failed.", "Paketprüfung fehlgeschlagen.",
        "La vérification du paquet a échoué.", "La verificación del paquete falló.", "Не удалось проверить пакет." } },
      // Aster speaks: first person, short, only in the bubble next to the eye.
      { "SayWelcome", new[] { "Ciao, sono Aster. Quando vuoi, cominciamo.", "Hi, I’m Aster. Ready when you are.", "Hallo, ich bin Aster. Wir können loslegen.", "Salut, moi c’est Aster. On y va quand vous voulez.", "Hola, soy Aster. Empezamos cuando quieras.", "Привет, я Aster. Начнём, когда скажете." } },
      { "SayWelcomeBack", new[] { "Con calma, non ho fretta.", "Take your time.", "Lass dir Zeit.", "Prenez votre temps.", "Con calma, no hay prisa.", "Не торопитесь." } },
      { "SayInstalling", new[] { "Dammi un minuto, mi sto sistemando.", "Give me a minute, I’m moving in.", "Gib mir eine Minute, ich richte mich ein.", "Une minute, je m’installe.", "Dame un minuto, me estoy instalando.", "Минутку, я обустраиваюсь." } },
      { "SayStop", new[] { "Mi fermo qui? Rimetto tutto com’era.", "Stop here? I’ll put everything back.", "Hier aufhören? Ich räume alles wieder auf.", "J’arrête là ? Je remets tout en place.", "¿Paro aquí? Lo dejo todo como estaba.", "Остановиться? Я верну всё как было." } },
      { "SayCancelling", new[] { "Va bene, torno indietro.", "Okay, undoing it.", "Okay, ich mache es rückgängig.", "D’accord, j’annule.", "Vale, lo deshago.", "Хорошо, отменяю." } },
      { "SayDone", new[] { "Fatto. Ci vediamo dentro!", "All done. See you inside!", "Fertig. Wir sehen uns drinnen!", "C’est fait. À tout de suite !", "Listo. ¡Nos vemos dentro!", "Готово. Увидимся внутри!" } },
      { "SayRestart", new[] { "Un riavvio e sono pronto.", "One restart and I’m ready.", "Ein Neustart, dann bin ich bereit.", "Un redémarrage et je suis prêt.", "Un reinicio y estoy listo.", "Одна перезагрузка, и я готов." } },
      { "SayCancelled", new[] { "Nessun problema. Sarà per un’altra volta.", "No problem. Another time.", "Kein Problem. Ein andermal.", "Pas de souci. Une autre fois.", "No pasa nada. Otra vez será.", "Ничего страшного. В другой раз." } },
      { "SayFailed", new[] { "Non ha funzionato. Mi dispiace.", "That didn’t work. Sorry.", "Das hat nicht geklappt. Tut mir leid.", "Ça n’a pas marché. Désolé.", "No ha funcionado. Lo siento.", "Не получилось. Простите." } },
      { "Next", new[] { "Avanti", "Next", "Weiter", "Suivant", "Siguiente", "Далее" } },
      { "WhereTitle", new[] { "Dove installare Aster", "Where to install Aster", "Wohin mit Aster", "Où installer Aster", "Dónde instalar Aster", "Куда установить Aster" } },
      { "WhereText", new[] { "La cartella proposta va bene quasi sempre. Servono circa 300 MB.", "The suggested folder is fine for most PCs. Aster needs about 300 MB.", "Der vorgeschlagene Ordner passt fast immer. Aster braucht etwa 300 MB.", "Le dossier proposé convient presque toujours. Il faut environ 300 Mo.", "La carpeta propuesta sirve casi siempre. Hacen falta unos 300 MB.", "Предложенная папка подходит почти всегда. Нужно около 300 МБ." } },
      { "ShortcutsTitle", new[] { "Dove trovare Aster", "Where to find Aster", "Wo du Aster findest", "Où trouver Aster", "Dónde encontrar Aster", "Где искать Aster" } },
      { "ShortcutsText", new[] { "Scegli i collegamenti e se aprire Aster appena pronto.", "Choose your shortcuts, and whether Aster opens as soon as it’s ready.", "Wähle die Verknüpfungen und ob Aster gleich danach startet.", "Choisissez les raccourcis, et si Aster s’ouvre dès qu’il est prêt.", "Elige los accesos directos y si Aster se abre en cuanto esté listo.", "Выберите ярлыки и запускать ли Aster сразу после установки." } },
      { "PermissionNote", new[] { "Al prossimo passo Windows ti chiederà l’autorizzazione.", "Windows will ask for your permission at the next step.", "Im nächsten Schritt fragt Windows nach deiner Erlaubnis.", "À l’étape suivante, Windows vous demandera l’autorisation.", "En el siguiente paso Windows te pedirá permiso.", "На следующем шаге Windows запросит разрешение." } },
      { "KeepTitle", new[] { "Cosa tenere", "What to keep", "Was bleiben soll", "Ce qu’il faut garder", "Qué conservar", "Что сохранить" } },
      { "DoneOpens", new[] { "Aster è pronto e si apre quando chiudi questa finestra.", "Aster is ready and opens when you close this window.", "Aster ist bereit und startet, wenn du dieses Fenster schließt.", "Aster est prêt et s’ouvre à la fermeture de cette fenêtre.", "Aster está listo y se abre al cerrar esta ventana.", "Aster готов и запустится, когда вы закроете это окно." } },
      { "BusyInfo", new[] { "Windows stava installando qualcos’altro e non ha finito in tempo (errore 1618). Riprova tra un minuto.", "Windows was installing something else and didn’t finish in time (error 1618). Try again in a minute.", "Windows hat gerade etwas anderes installiert und wurde nicht rechtzeitig fertig (Fehler 1618). Versuch es in einer Minute erneut.", "Windows installait autre chose et n’a pas terminé à temps (erreur 1618). Réessayez dans une minute.", "Windows estaba instalando otra cosa y no terminó a tiempo (error 1618). Vuelve a intentarlo en un minuto.", "Windows устанавливала что-то другое и не успела закончить (ошибка 1618). Повторите через минуту." } },
      { "BlockedTitle", new[] { "Installato, ma Windows lo blocca", "Installed, but Windows is blocking it", "Installiert, aber Windows blockiert es", "Installé, mais Windows le bloque", "Instalado, pero Windows lo bloquea", "Установлен, но Windows его блокирует" } },
      { "BlockedInfo", new[] { "I file di Aster sono al loro posto, ma Windows non lo lascia avviare (errore {0}). Di solito è Controllo intelligente delle app, in Sicurezza di Windows.", "Aster’s files are in place, but Windows won’t let it start (error {0}). This is usually Smart App Control, in Windows Security.", "Die Dateien von Aster sind an ihrem Platz, aber Windows lässt es nicht starten (Fehler {0}). Meist liegt das an Smart App Control in Windows-Sicherheit.", "Les fichiers d’Aster sont en place, mais Windows l’empêche de démarrer (erreur {0}). C’est en général le Contrôle intelligent des applications, dans Sécurité Windows.", "Los archivos de Aster están en su sitio, pero Windows no lo deja iniciar (error {0}). Suele ser Control inteligente de aplicaciones, en Seguridad de Windows.", "Файлы Aster на месте, но Windows не даёт его запустить (ошибка {0}). Обычно это «Интеллектуальное управление приложениями» в «Безопасности Windows»." } },
      { "SayWhere", new[] { "Dove mi metto? Qui va benissimo.", "Where do I go? This spot is fine.", "Wohin mit mir? Hier passt es gut.", "Je me mets où ? Ici, c’est très bien.", "¿Dónde me pongo? Aquí está bien.", "Куда мне встать? Здесь вполне подойдёт." } },
      { "SayShortcuts", new[] { "Dove vuoi trovarmi?", "Where do you want to find me?", "Wo willst du mich finden?", "Où voulez-vous me trouver ?", "¿Dónde quieres encontrarme?", "Где вам удобнее меня находить?" } },
      { "SayKeep", new[] { "Lascio qui le tue cose?", "Shall I leave your things here?", "Soll ich deine Sachen hierlassen?", "Je laisse vos affaires ici ?", "¿Dejo aquí tus cosas?", "Оставить ваши вещи здесь?" } },
      { "SayHalfway", new[] { "Sono a metà.", "Halfway there.", "Die Hälfte ist geschafft.", "J’en suis à la moitié.", "Voy por la mitad.", "Половина готова." } },
      { "SayAlmost", new[] { "Ci sono quasi.", "Almost done.", "Gleich fertig.", "J’y suis presque.", "Ya casi está.", "Почти готово." } },
      { "SayHalfwayRemoved", new[] { "Metà valigia è fatta.", "Half packed.", "Halb gepackt.", "La valise est à moitié faite.", "Media maleta hecha.", "Половина собрана." } },
      { "SayAlmostRemoved", new[] { "Ancora un attimo.", "Just a moment more.", "Noch einen Moment.", "Encore un instant.", "Un momento más.", "Ещё мгновение." } },
      { "SayBlocked", new[] { "Sono qui, ma Windows non mi lascia partire.", "I’m here, but Windows won’t let me start.", "Ich bin da, aber Windows lässt mich nicht starten.", "Je suis là, mais Windows m’empêche de démarrer.", "Estoy aquí, pero Windows no me deja arrancar.", "Я здесь, но Windows не даёт мне запуститься." } },
      { "SayPoke1", new[] { "Ahi. Quello è il mio occhio.", "Ow. That’s my eye.", "Au. Das ist mein Auge.", "Aïe. C’est mon œil.", "Ay. Ese es mi ojo.", "Ай. Это мой глаз." } },
      { "SayPoke2", new[] { "Ti stai divertendo?", "Having fun?", "Macht das Spaß?", "Vous vous amusez ?", "¿Te diviertes?", "Весело вам?" } },
      { "SayPoke3", new[] { "Ok, basta così.", "Okay, that’s enough.", "Okay, das reicht.", "Bon, ça suffit.", "Vale, ya basta.", "Ладно, хватит." } },
      { "SayPoke4", new[] { "Va bene, continua pure, se ti diverte.", "Fine. Keep going, if it makes you happy.", "Na gut. Mach weiter, wenn es dich freut.", "Très bien. Continuez, si ça vous amuse.", "Está bien. Sigue, si te hace feliz.", "Ладно. Продолжайте, если вам так нравится." } },
      { "SayPoke5", new[] { "Io ho un occhio solo, sai.", "I only have the one eye, you know.", "Ich habe nur das eine Auge, weißt du.", "Je n’ai qu’un œil, vous savez.", "Solo tengo un ojo, ¿sabes?", "У меня, между прочим, всего один глаз." } },
      // Finishing an installation.
      { "LaunchNow", new[] { "Avvia Aster alla fine", "Start Aster when it’s done", "Aster danach starten", "Lancer Aster à la fin", "Iniciar Aster al terminar", "Запустить Aster по завершении" } },
      // Uninstalling: Windows Settings → Apps → Uninstall opens these pages.
      { "UninstallWindow", new[] { "Disinstallazione di Aster", "Uninstall Aster", "Aster deinstallieren", "Désinstallation d’Aster", "Desinstalación de Aster", "Удаление Aster" } },
      { "UninstallTitle", new[] { "Disinstalla Aster", "Uninstall Aster", "Aster deinstallieren", "Désinstaller Aster", "Desinstalar Aster", "Удалить Aster" } },
      { "UninstallText", new[] { "Aster verrà rimosso da questo PC. Se è aperto, verrà chiuso.", "Aster will be removed from this PC. If it’s open, it will be closed.", "Aster wird von diesem PC entfernt. Ist es geöffnet, wird es geschlossen.", "Aster va être supprimé de ce PC. S’il est ouvert, il sera fermé.", "Aster se quitará de este PC. Si está abierto, se cerrará.", "Aster будет удалён с этого компьютера. Если он открыт, он закроется." } },
      { "KeepData", new[] { "Mantieni i dati per le installazioni future", "Keep my data for future installations",
        "Meine Daten für spätere Installationen behalten", "Conserver mes données pour une prochaine installation",
        "Conservar mis datos para futuras instalaciones", "Сохранить данные для будущих установок" } },
      { "KeepDataOn", new[] {
        "Impostazioni, copertine, accessi e giochi installati da Aster restano su questo PC: li ritroverai se reinstalli Aster.",
        "Your settings, artwork, sign-ins and the games Aster installed stay on this PC, ready if you install Aster again.",
        "Einstellungen, Cover, Anmeldungen und die von Aster installierten Spiele bleiben auf diesem PC, falls du Aster wieder installierst.",
        "Vos réglages, illustrations, connexions et les jeux installés par Aster restent sur ce PC, prêts si vous réinstallez Aster.",
        "Tus ajustes, carátulas, inicios de sesión y los juegos instalados por Aster se quedan en este PC, listos si vuelves a instalar Aster.",
        "Настройки, обложки, входы в аккаунты и игры, установленные через Aster, останутся на компьютере на случай, если вы снова установите Aster." } },
      { "KeepDataOff", new[] {
        "Verranno eliminati anche impostazioni, copertine, accessi salvati e i giochi installati da Aster nella sua cartella. Non si potranno recuperare.",
        "Your settings, artwork, saved sign-ins and the games Aster installed in its folder will be deleted too. They can’t be recovered.",
        "Auch Einstellungen, Cover, gespeicherte Anmeldungen und die von Aster in seinem Ordner installierten Spiele werden gelöscht. Sie lassen sich nicht wiederherstellen.",
        "Vos réglages, illustrations, connexions enregistrées et les jeux installés par Aster dans son dossier seront aussi supprimés. Ils ne pourront pas être récupérés.",
        "También se borrarán tus ajustes, carátulas, inicios de sesión guardados y los juegos instalados por Aster en su carpeta. No se podrán recuperar.",
        "Также будут удалены настройки, обложки, сохранённые входы и игры, установленные Aster в свою папку. Восстановить их будет нельзя." } },
      { "Uninstall", new[] { "Disinstalla", "Uninstall", "Deinstallieren", "Désinstaller", "Desinstalar", "Удалить" } },
      { "RemovingTitle", new[] { "Disinstallazione in corso", "Uninstalling Aster", "Aster wird deinstalliert", "Désinstallation en cours", "Desinstalando Aster", "Идёт удаление" } },
      { "RemovingInfo", new[] { "Aster sta togliendo i suoi file da questo PC.", "Aster is removing its files from this PC.",
        "Aster entfernt seine Dateien von diesem PC.", "Aster supprime ses fichiers de ce PC.", "Aster está quitando sus archivos de este PC.",
        "Aster удаляет свои файлы с компьютера." } },
      { "StepClosing", new[] { "Chiusura di Aster", "Closing Aster", "Aster wird geschlossen", "Fermeture d’Aster", "Cerrando Aster", "Закрытие Aster" } },
      { "StepRemoving", new[] { "Rimozione del programma", "Removing the program", "Programm wird entfernt", "Suppression du programme", "Quitando el programa", "Удаление программы" } },
      { "StepData", new[] { "Eliminazione dei dati", "Deleting data", "Daten werden gelöscht", "Suppression des données", "Borrando datos", "Удаление данных" } },
      { "RemoveStopInfo", new[] { "Se interrompi ora, Windows lascia Aster com’era.", "If you stop now, Windows leaves Aster as it was.",
        "Wenn du jetzt stoppst, lässt Windows Aster, wie es war.", "Si vous arrêtez maintenant, Windows laisse Aster tel quel.",
        "Si te detienes ahora, Windows deja Aster como estaba.", "Если остановить сейчас, Windows оставит Aster как было." } },
      { "RemovedTitle", new[] { "Aster è stato disinstallato", "Aster has been uninstalled", "Aster wurde deinstalliert", "Aster a été désinstallé",
        "Aster se ha desinstalado", "Aster удалён" } },
      { "RemovedKept", new[] { "I tuoi dati sono rimasti su questo PC: li ritroverai se reinstalli Aster.",
        "Your data is still on this PC, ready if you install Aster again.", "Deine Daten sind noch auf diesem PC, falls du Aster wieder installierst.",
        "Vos données sont toujours sur ce PC, prêtes si vous réinstallez Aster.", "Tus datos siguen en este PC, listos si vuelves a instalar Aster.",
        "Ваши данные остались на компьютере на случай, если вы снова установите Aster." } },
      { "RemovedAll", new[] { "Sono stati eliminati anche tutti i dati di Aster.", "All of Aster’s data has been deleted too.",
        "Auch alle Daten von Aster wurden gelöscht.", "Toutes les données d’Aster ont aussi été supprimées.",
        "También se han borrado todos los datos de Aster.", "Все данные Aster тоже удалены." } },
      { "RemovedLeft", new[] { "Aster è stato rimosso, ma alcuni file erano in uso e sono rimasti qui: {0}. Puoi eliminarli a mano.",
        "Aster has been removed, but some files were in use and are still here: {0}. You can delete them yourself.",
        "Aster wurde entfernt, aber einige Dateien waren in Benutzung und sind noch hier: {0}. Du kannst sie selbst löschen.",
        "Aster a été supprimé, mais certains fichiers étaient utilisés et sont toujours ici : {0}. Vous pouvez les supprimer vous-même.",
        "Aster se ha quitado, pero algunos archivos estaban en uso y siguen aquí: {0}. Puedes borrarlos tú.",
        "Aster удалён, но некоторые файлы были заняты и остались здесь: {0}. Их можно удалить вручную." } },
      { "RemovedRestart", new[] { "Riavvia Windows per completare.", "Restart Windows to finish.", "Starte Windows neu, um den Vorgang abzuschließen.",
        "Redémarrez Windows pour terminer.", "Reinicia Windows para terminar.", "Перезагрузите Windows, чтобы завершить." } },
      { "RemoveCancelledTitle", new[] { "Disinstallazione annullata", "Uninstall cancelled", "Deinstallation abgebrochen", "Désinstallation annulée",
        "Desinstalación cancelada", "Удаление отменено" } },
      { "RemoveCancelledInfo", new[] { "Aster è rimasto installato com’era.", "Aster is still installed, as it was.", "Aster bleibt installiert, wie es war.",
        "Aster reste installé comme avant.", "Aster sigue instalado como estaba.", "Aster остался установлен, как был." } },
      { "RemoveFailedTitle", new[] { "Disinstallazione non riuscita", "Uninstall failed", "Deinstallation fehlgeschlagen", "Échec de la désinstallation",
        "La desinstalación falló", "Не удалось удалить Aster" } },
      { "RemoveFailedInfo", new[] { "Windows Installer non è riuscito a rimuovere Aster (errore {0}). I tuoi dati non sono stati toccati.",
        "Windows Installer could not remove Aster (error {0}). Your data hasn’t been touched.",
        "Windows Installer konnte Aster nicht entfernen (Fehler {0}). Deine Daten wurden nicht angerührt.",
        "Windows Installer n’a pas pu supprimer Aster (erreur {0}). Vos données n’ont pas été touchées.",
        "Windows Installer no pudo quitar Aster (error {0}). Tus datos no se han tocado.",
        "Установщику Windows не удалось удалить Aster (ошибка {0}). Ваши данные не затронуты." } },
      { "RegisterFailed", new[] { "Aster è installato, ma Windows non lo mostra tra le app installate ({0}).",
        "Aster is installed, but Windows doesn’t list it among installed apps ({0}).",
        "Aster ist installiert, aber Windows führt es nicht unter den installierten Apps ({0}).",
        "Aster est installé, mais Windows ne l’affiche pas parmi les applications installées ({0}).",
        "Aster está instalado, pero Windows no lo muestra entre las aplicaciones instaladas ({0}).",
        "Aster установлен, но Windows не показывает его среди установленных приложений ({0})." } },
      { "SayUninstall", new[] { "Te ne vai già?", "Leaving already?", "Du gehst schon?", "Vous partez déjà ?", "¿Ya te vas?", "Уже уходите?" } },
      { "SayRemoving", new[] { "Faccio le valigie. Un minuto.", "Packing up. One minute.", "Ich packe. Eine Minute.", "Je fais mes valises. Une minute.", "Hago las maletas. Un minuto.", "Собираю вещи. Минутку." } },
      { "SayStopRemove", new[] { "Ci hai ripensato?", "Changed your mind?", "Hast du es dir anders überlegt?", "Vous avez changé d’avis ?", "¿Te lo has pensado mejor?", "Передумали?" } },
      { "SayRemoved", new[] { "Me ne sono andato. Torna quando vuoi!", "I’m gone. Come back anytime!", "Ich bin weg. Komm jederzeit wieder!", "Je suis parti. Revenez quand vous voulez !", "Ya me he ido. ¡Vuelve cuando quieras!", "Я ушёл. Возвращайтесь когда угодно!" } },
      { "SayRemoveCancelled", new[] { "Allora resto!", "Then I’m staying!", "Dann bleibe ich!", "Alors je reste !", "¡Entonces me quedo!", "Тогда я остаюсь!" } },
    };

    internal static string Get(string key) {
      string[] values;
      if (!Table.TryGetValue(key, out values)) return key;
      return values[Language < 0 ? 1 : Language];
    }

    // An error in English: Windows' own messages (Win32Exception) come in the language of Windows, so they become
    // an English sentence with the error number; .NET's are English already (see Program.SpeakEnglish).
    internal static string Describe(Exception error) {
      var windows = error as Win32Exception;
      if (windows != null) return Format("WindowsError", windows.NativeErrorCode);
      return String.IsNullOrWhiteSpace(error.Message) ? Format("WindowsError", error.HResult) : error.Message;
    }

    internal static string Format(string key, object value) {
      return String.Format(Program.English, Get(key), value);
    }
  }

  internal static class Package {
    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate int Handler(IntPtr context, uint type, uint record);
    [DllImport("msi.dll", CharSet=CharSet.Unicode)] private static extern uint MsiInstallProduct(string package, string properties);
    [DllImport("msi.dll", CharSet=CharSet.Unicode)] private static extern uint MsiConfigureProductEx(string product, int level, int state, string properties);
    [DllImport("msi.dll", CharSet=CharSet.Unicode)] private static extern uint MsiEnumRelatedProducts(string upgradeCode, uint reserved, uint index, StringBuilder product);
    [DllImport("msi.dll")] private static extern uint MsiSetInternalUI(uint level, IntPtr owner);
    [DllImport("msi.dll")] private static extern uint MsiSetExternalUIRecord(Handler handler, uint filter, IntPtr context, out IntPtr previous);
    [DllImport("msi.dll")] private static extern int MsiRecordGetInteger(uint record, uint field);

    private static string CacheRoot { get { return Path.Combine(Registration.Folder, "InstallerCache"); } }

    // Retain the original media in a protected path so Windows Installer can repair offline.
    private static string Cache(string root, string name, string digest, string fileName) {
      string path = Path.Combine(root, fileName);
      bool repair = false;
      if (File.Exists(path)) {
        using (var existing = File.OpenRead(path))
          if (Program.VerifiedFile(existing, digest)) return path;
        repair = true;
      }
      string temporary = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
      try {
        using (var target = new FileStream(temporary, FileMode.CreateNew, FileAccess.ReadWrite, FileShare.None))
        using (var source = Program.Assembly.GetManifestResourceStream(name)) {
          source.CopyTo(target); target.Position = 0;
          if (!Program.VerifiedFile(target, digest)) throw new InvalidDataException(Lang.Get("PackageInvalid"));
        }
        try {
          if (repair) File.Replace(temporary, path, null);
          else File.Move(temporary, path);
        }
        catch (IOException) {
          using (var existing = File.OpenRead(path))
            if (!Program.VerifiedFile(existing, digest)) throw;
        }
        return path;
      } finally { File.Delete(temporary); }
    }

    private static string Resource(string name) {
      using (var reader = new StreamReader(Program.Assembly.GetManifestResourceStream(name)))
        return reader.ReadToEnd().Trim();
    }

    internal static uint Install(string options, Func<bool> cancel, Action<int> update) {
      string key = Resource("package.sha256");
      string dir = Path.Combine(CacheRoot, key);
      Directory.CreateDirectory(dir);
      string package = Cache(dir, "Aster.msi", "package.sha256", "Aster.msi");
      string transformKey = Resource("options.sha256");
      string transform = Cache(dir, "AsterOptions.mst", "options.sha256", "Options-" + transformKey + ".mst");
      options += " TRANSFORMSSECURE=1 TRANSFORMS=\"" + transform + "\"";
      if (cancel()) return 1602;
      uint result = Busy(delegate { return Run(delegate { return MsiInstallProduct(package, options); }, cancel, update); }, cancel);
      if (result == 0 || result == 3010) {
        // Copies kept for earlier versions are no use once this one is installed.
        foreach (var older in Directory.GetDirectories(CacheRoot))
          if (!Path.GetFileName(older).Equals(key, StringComparison.OrdinalIgnoreCase)) Files.Delete(older, 1);
      }
      return result;
    }

    /// <summary>Every installed Aster, whatever setup installed it (they share the MSI's upgrade code).</summary>
    internal static System.Collections.Generic.List<string> Installed() {
      string upgrade = Resource("upgrade.code");
      var products = new System.Collections.Generic.List<string>();
      for (uint index = 0; ; index++) {
        var product = new StringBuilder(39);
        if (MsiEnumRelatedProducts(upgrade, 0, index, product) != 0) break;
        products.Add(product.ToString());
      }
      return products;
    }

    internal static uint Remove(string product, Func<bool> cancel, Action<int> update) {
      // INSTALLLEVEL_DEFAULT, INSTALLSTATE_ABSENT.
      return Busy(delegate { return Run(delegate { return MsiConfigureProductEx(product, 0, 2, "REBOOT=ReallySuppress"); }, cancel, update); }, cancel);
    }

    /// <summary>Whether Windows lets the installed Aster start: 0, or the error it gave. Aster is started in the mode
    /// that only waits for its input to close (no window), and that input is closed at once.</summary>
    internal static int StartCheck(string executable) {
      try {
        using (var probe = Process.Start(new ProcessStartInfo(executable, "--restore-shell-on-exit") {
            UseShellExecute = false, RedirectStandardInput = true, CreateNoWindow = true })) {
          probe.StandardInput.Close();
          if (!probe.WaitForExit(8000)) { try { probe.Kill(); } catch (Exception) { } }
        }
        return 0;
      } catch (Win32Exception e) { return e.NativeErrorCode == 0 ? -1 : e.NativeErrorCode; }
      catch (Exception) { return 0; }
    }

    /// <summary>Windows installs one thing at a time. When something else is being installed
    /// (error 1618: an update, a driver, another copy of this setup) wait for it to end instead of failing.</summary>
    private static uint Busy(Func<uint> work, Func<bool> cancel) {
      uint result = work();
      for (int attempt = 0; result == 1618 && attempt < 60 && !cancel(); attempt++) {
        Thread.Sleep(2000);
        result = work();
      }
      return result;
    }

    // Runs one Windows Installer call with its progress reported to update (-1: no percentage yet).
    private static uint Run(Func<uint> call, Func<bool> cancel, Action<int> update) {
      int total = 0, position = 0, direction = 1, increment = 0, previousPercent = -2;
      Handler handler = delegate(IntPtr context, uint type, uint record) {
        if (cancel()) return 2;
        switch (type >> 24) {
          case 10:
            int value = MsiRecordGetInteger(record, 2);
            switch (MsiRecordGetInteger(record, 1)) {
              case 0: total = Math.Max(0,value); direction = MsiRecordGetInteger(record,3)==0 ? 1 : -1; position = direction>0 ? 0 : total; increment=0; break;
              case 1: increment = MsiRecordGetInteger(record,3)!=0 ? Math.Max(0,value) : 0; break;
              case 2: position += direction*value; break;
              case 3: total += value; break;
            }
            break;
          case 9: position += direction*increment; break;
          default: return 1;
        }
        int percent = total > 0 ? (int)Math.Max(0,Math.Min(100,(100L*position)/total)) : -1;
        if (percent != previousPercent) { previousPercent = percent; update(percent); }
        return 1;
      };
      uint previousUI = MsiSetInternalUI(2, IntPtr.Zero); IntPtr previous;
      try {
        var register = MsiSetExternalUIRecord(handler, (1u<<10)|(1u<<9)|(1u<<8), IntPtr.Zero, out previous);
        if (register != 0) throw new Win32Exception((int)register);
        try { return call(); }
        finally { MsiSetExternalUIRecord(null, 0, IntPtr.Zero, out previous); GC.KeepAlive(handler); }
      } finally { MsiSetInternalUI(previousUI, IntPtr.Zero); }
    }
  }

  // Aster in Windows Settings → Apps. Windows Installer's own entry is hidden (ARPSYSTEMCOMPONENT, set by the
  // transform Build.ps1 makes); this one starts a copy of this setup with /uninstall, so uninstalling asks whether
  // to keep the data. The copy lives next to the installer cache, in Common Files\Aster.
  internal static class Registration {
    private const string Key = @"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Aster";
    internal static string Folder {
      get { return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonProgramFiles), "Aster"); }
    }
    internal static string SetupPath { get { return Path.Combine(Folder, "Setup", "Aster Setup.exe"); } }

    internal static void Register(string installFolder) {
      string target = SetupPath, self = Path.GetFullPath(Program.Assembly.Location);
      Directory.CreateDirectory(Path.GetDirectoryName(target));
      if (!self.Equals(target, StringComparison.OrdinalIgnoreCase)) {
        string temporary = target + ".new";
        File.Copy(self, temporary, true);
        if (!File.Exists(target)) File.Move(temporary, target);
        else {
          try { File.Replace(temporary, target, null); }
          // Still running from an uninstall window left open: replaced at the next restart.
          catch (IOException) { Native.MoveFileEx(temporary, target, Native.ReplaceExisting | Native.DelayUntilReboot); }
        }
      }
      using (var key = Microsoft.Win32.Registry.LocalMachine.CreateSubKey(Key)) {
        key.SetValue("DisplayName", "Aster");
        key.SetValue("DisplayVersion", Program.Version);
        key.SetValue("Publisher", "LoZazaMastro");
        key.SetValue("DisplayIcon", Path.Combine(installFolder, "aster.exe") + ",0");
        key.SetValue("InstallLocation", installFolder);
        key.SetValue("UninstallString", "\"" + target + "\" /uninstall");
        key.SetValue("NoModify", 1, Microsoft.Win32.RegistryValueKind.DWord);
        key.SetValue("NoRepair", 1, Microsoft.Win32.RegistryValueKind.DWord);
        key.SetValue("EstimatedSize", SizeInKilobytes(installFolder), Microsoft.Win32.RegistryValueKind.DWord);
        key.SetValue("InstallDate", DateTime.Now.ToString("yyyyMMdd", CultureInfo.InvariantCulture));
      }
    }

    private static int SizeInKilobytes(string folder) {
      long total = 0;
      try { foreach (var file in new DirectoryInfo(folder).GetFiles("*", SearchOption.AllDirectories)) total += file.Length; }
      catch (IOException) { } catch (UnauthorizedAccessException) { }
      return (int)Math.Min(int.MaxValue, total / 1024);
    }

    internal static string InstallLocation() {
      try {
        using (var key = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(Key)) {
          string value = key == null ? null : key.GetValue("InstallLocation") as string;
          return String.IsNullOrEmpty(value) ? null : Program.Folder(value);
        }
      } catch (Exception) { return null; }
    }

    internal static void Unregister() {
      Microsoft.Win32.Registry.LocalMachine.DeleteSubKeyTree(Key, false);
    }

    // The installer cache and this setup's copy go too; a file still running goes at the next restart.
    internal static void Forget() {
      Files.Delete(Path.Combine(Folder, "InstallerCache"), 4);
      string setup = Path.GetDirectoryName(SetupPath);
      if (Directory.Exists(setup)) {
        foreach (var file in Directory.GetFiles(setup)) {
          try { File.Delete(file); } catch (Exception) { Native.MoveFileEx(file, null, Native.DelayUntilReboot); }
        }
        try { Directory.Delete(setup); } catch (Exception) { Native.MoveFileEx(setup, null, Native.DelayUntilReboot); }
      }
      try { Directory.Delete(Folder); } catch (Exception) { Native.MoveFileEx(Folder, null, Native.DelayUntilReboot); }
    }
  }

  // Uninstalling: close Aster, remove the program with Windows Installer, and, if asked, everything Aster made.
  internal sealed class Removal {
    internal bool KeepData;
    // The user's AppData folders (Local and Roaming), from the copy that runs as the user.
    internal readonly string Local, Roaming;
    // Folders that couldn't be deleted (files in use), shown at the end.
    internal readonly System.Collections.Generic.List<string> Left = new System.Collections.Generic.List<string>();
    private const string Identifier = "com.lozazamastro.aster";

    internal Removal(bool keep, string local, string roaming) {
      foreach (var folder in new[] { local, roaming })
        if (String.IsNullOrEmpty(folder) || !Path.IsPathRooted(folder) || folder.IndexOfAny(Path.GetInvalidPathChars()) >= 0)
          throw new ArgumentException(Lang.Get("InvalidFolder"));
      KeepData = keep; Local = Path.GetFullPath(local); Roaming = Path.GetFullPath(roaming);
    }

    internal static Removal ForCurrentUser(bool keep) {
      return new Removal(keep, Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData));
    }

    internal uint Run(Func<bool> cancel, Action<int> progress, Action<string> step) {
      string installed = Registration.InstallLocation();
      step("StepClosing");
      CloseAster(installed);
      if (cancel()) return 1602;
      step("StepRemoving");
      uint result = 0;
      foreach (var product in Package.Installed()) {
        uint code = Package.Remove(product, cancel, progress);
        // 1605: already gone.
        if (code == 3010) result = 3010; else if (code != 0 && code != 1605) return code;
      }
      try { Registration.Unregister(); } catch (Exception) { }
      Registration.Forget();
      ForgetStartWithWindows(installed);
      if (!KeepData) {
        step("StepData");
        foreach (var folder in DataFolders()) if (!Files.Delete(folder, 12)) Left.Add(folder);
      }
      return result;
    }

    // %LOCALAPPDATA%\Aster (only if it says it's Aster's), and what earlier versions and test builds left in AppData.
    internal System.Collections.Generic.List<string> DataFolders() {
      var folders = new System.Collections.Generic.List<string>();
      string root = Path.Combine(Local, "Aster");
      if (File.Exists(Path.Combine(root, ".aster-root")) || File.Exists(Path.Combine(root, "migration.json"))) folders.Add(root);
      foreach (var parent in new[] { Local, Roaming }) {
        if (!Directory.Exists(parent)) continue;
        foreach (var folder in Directory.GetDirectories(parent, Identifier + "*")) {
          string name = Path.GetFileName(folder);
          if (name.Equals(Identifier, StringComparison.OrdinalIgnoreCase) ||
              name.StartsWith(Identifier + ".", StringComparison.OrdinalIgnoreCase)) folders.Add(folder);
        }
      }
      return folders;
    }

    // Asks Aster to close, then ends it: files in use would stay behind.
    private static void CloseAster(string installed) {
      foreach (var process in Process.GetProcessesByName("aster")) {
        try {
          string path = process.MainModule.FileName;
          bool ours = installed != null ? String.Equals(Path.GetDirectoryName(path), installed, StringComparison.OrdinalIgnoreCase) :
            FileVersionInfo.GetVersionInfo(path).ProductName == "Aster";
          if (!ours) continue;
          if (process.CloseMainWindow() && process.WaitForExit(3000)) continue;
          process.Kill();
          process.WaitForExit(5000);
        } catch (Exception) {
        } finally { process.Dispose(); }
      }
      // Its WebView2 processes end with it, a moment later.
      Thread.Sleep(800);
    }

    // «Start with Windows» points at a program that is gone.
    private static void ForgetStartWithWindows(string installed) {
      // Aster as this account's Windows shell (Gaming Mode as a console): without Aster the next sign-in would
      // find no desktop. The package removes it too; this covers an Aster that was already removed by hand.
      try {
        using (var logon = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows NT\CurrentVersion\Winlogon", true)) {
          string shell = logon == null ? null : logon.GetValue("Shell") as string;
          if (shell != null && shell.IndexOf("aster.exe", StringComparison.OrdinalIgnoreCase) >= 0) logon.DeleteValue("Shell", false);
        }
      } catch (Exception) { }
      try {
        using (var run = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run", true)) {
          if (run == null) return;
          foreach (var name in run.GetValueNames()) {
            string command = run.GetValue(name) as string;
            if (command == null || command.IndexOf("aster.exe", StringComparison.OrdinalIgnoreCase) < 0) continue;
            if (installed != null && command.IndexOf(installed, StringComparison.OrdinalIgnoreCase) < 0) continue;
            run.DeleteValue(name, false);
          }
        }
      } catch (Exception) { }
    }
  }

  internal static class Files {
    // Deletes a file or a folder with everything in it; links are removed, never what they point to. Paths longer
    // than 260 characters work (see Main). Files in use get a few more tries, half a second apart.
    internal static bool Delete(string path, int attempts) {
      string full = path.StartsWith(@"\\?\", StringComparison.Ordinal) ? path : @"\\?\" + path;
      for (int attempt = 0; attempt < attempts; attempt++) {
        try {
          if (!Exists(full)) return true;
          DeleteEntry(full);
          return true;
        } catch (IOException) { } catch (UnauthorizedAccessException) { }
        if (attempt + 1 < attempts) Thread.Sleep(500);
      }
      return !Exists(full);
    }

    private static bool Exists(string path) { return Directory.Exists(path) || File.Exists(path); }

    private static void DeleteEntry(string path) {
      var attributes = File.GetAttributes(path);
      if ((attributes & FileAttributes.ReadOnly) != 0) File.SetAttributes(path, attributes & ~FileAttributes.ReadOnly);
      if ((attributes & FileAttributes.Directory) == 0) { File.Delete(path); return; }
      if ((attributes & FileAttributes.ReparsePoint) == 0)
        foreach (var entry in Directory.GetFileSystemEntries(path)) DeleteEntry(entry);
      Directory.Delete(path, false);
    }
  }

  internal static class Launcher {
    // Starts Aster as the signed-in user, never as administrator: from an elevated setup, Explorer (which runs as
    // the user) is asked to open it.
    internal static void Start(string executable, bool elevated) {
      try {
        if (!File.Exists(executable)) return;
        ProcessStartInfo start;
        if (elevated) {
          string explorer = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "explorer.exe");
          start = new ProcessStartInfo(explorer, "\"" + executable + "\"") { UseShellExecute = false };
        } else {
          start = new ProcessStartInfo(executable) { UseShellExecute = true, WorkingDirectory = Path.GetDirectoryName(executable) };
        }
        using (Process.Start(start)) { }
      } catch (Exception) { }
    }
  }

  internal static class Native {
    internal const int ReplaceExisting = 1, DelayUntilReboot = 4;
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    internal static extern bool MoveFileEx(string existing, string replacement, int flags);
    // English system messages (FormatMessage) for the calling thread, where Windows has them.
    [DllImport("kernel32.dll")]
    internal static extern ushort SetThreadUILanguage(ushort language);
  }
}
