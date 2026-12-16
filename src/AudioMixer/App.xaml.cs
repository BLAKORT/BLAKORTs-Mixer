using System.Threading;
using System.Windows;

namespace AudioMixer;

public partial class App : Application
{
    const string InstanceName = "AudioMixer-single-instance";
    Mutex? single;

    // For a restart: lets the new copy start as the first instance.
    public void ReleaseSingleInstance()
    {
        single?.ReleaseMutex();
        single?.Dispose();
        single = null;
    }

    protected override void OnStartup(StartupEventArgs e)
    {
        // Only one copy may run: two would both play into VB-Cable and Discord would hear everything twice.
        // A second start (e.g. from the Start menu while it sits in the tray) just shows the running window.
        single = new Mutex(true, InstanceName, out var first);
        var showSignal = new EventWaitHandle(false, EventResetMode.AutoReset, InstanceName + "-show");
        if (!first)
        {
            showSignal.Set();
            Shutdown();
            return;
        }

        var window = new MainWindow();
        if (!e.Args.Contains("--tray")) window.ShowFromTray(); // --tray: started by Windows at sign-in
        new Thread(() => { while (showSignal.WaitOne()) Dispatcher.Invoke(window.ShowFromTray); }) { IsBackground = true }.Start();
    }
}
