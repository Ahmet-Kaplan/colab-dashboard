// Colab Dashboard portable launcher (CDX-7).
// Compiled by scripts/build-portable.ps1 with the .NET Framework csc.exe. The portable EXE layout is:
//   [launcher.exe][app exe][WebView2 fixed-version CAB]
//   [versionLen:4][version utf8][appSha256 ascii:64][runtimeSha256 ascii:64]
//   [appSize:8][runtimeSize:8][magic:16]
// On first launch the launcher verifies both payload hashes, writes the app executable + extracts
// the runtime CAB into %LOCALAPPDATA%\colab-dashboard\webview2\<version>-<sha8> (with a lock file),
// then starts the app with WEBVIEW2_BROWSER_EXECUTABLE_FOLDER pointing at the bundled runtime.
// Later launches reuse the cache and skip extraction entirely.

using System;
using System.Diagnostics;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Threading;

static class PortableLauncher
{
    const string Magic = "COLABPORTABLEV1!";
    const string AppExeName = "colab-dashboard.exe";
    const string WebViewExeName = "msedgewebview2.exe";
    const string LockFileName = "webview2.lock";
    const int TrailerFixedLen = 16 + 8 + 8 + 64 + 64 + 4;

    static int Main(string[] args)
    {
        bool preflight = false;
        var forward = new System.Collections.Generic.List<string>();
        for (int i = 0; i < args.Length; i++)
        {
            if (args[i] == "--portable-preflight")
            {
                preflight = true;
                continue;
            }
            forward.Add(args[i]);
        }
        try
        {
            string self = Process.GetCurrentProcess().MainModule.FileName;
            TrailerInfo info = ReadTrailer(self);
            string cacheDir = CacheDirectory(info.Version, info.RuntimeSha256);
            Directory.CreateDirectory(cacheDir);
            string lockPath = Path.Combine(cacheDir, LockFileName);
            string runtimeDir;
            bool cacheHit;
            using (AcquireLock(cacheDir))
            {
                cacheHit = IsCacheValid(cacheDir, lockPath, info, out runtimeDir);
                if (!cacheHit)
                {
                    ExtractPayload(self, cacheDir, info);
                    runtimeDir = FindRuntimeDir(cacheDir);
                    if (runtimeDir == null)
                    {
                        throw new Exception("WebView2 runtime not found after extraction (missing " + WebViewExeName + ").");
                    }
                    WriteLockFile(lockPath, info, runtimeDir);
                }
            }
            if (runtimeDir == null) runtimeDir = FindRuntimeDir(cacheDir);
            if (runtimeDir == null)
            {
                throw new Exception("WebView2 runtime directory is missing in cache " + cacheDir);
            }
            if (preflight)
            {
                Console.WriteLine("cache=" + (cacheHit ? "hit" : "miss"));
                Console.WriteLine("cache_dir=" + cacheDir);
                Console.WriteLine("lock=" + lockPath);
                Console.WriteLine("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER=" + runtimeDir);
                return 0;
            }
            string appExe = Path.Combine(cacheDir, AppExeName);
            if (!File.Exists(appExe))
            {
                throw new Exception("Embedded application executable is missing: " + appExe);
            }
            return RunApp(appExe, cacheDir, runtimeDir, forward);
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine("portable launcher: " + ex.Message);
            return 1;
        }
    }

    sealed class TrailerInfo
    {
        public long AppOffset;
        public long RuntimeOffset;
        public long AppSize;
        public long RuntimeSize;
        public string Version;
        public string AppSha256;
        public string RuntimeSha256;
    }

    static TrailerInfo ReadTrailer(string self)
    {
        using (var fs = new FileStream(self, FileMode.Open, FileAccess.Read, FileShare.Read))
        {
            long len = fs.Length;
            if (len < TrailerFixedLen + 1)
            {
                throw new Exception("File is too small to be a portable package.");
            }
            fs.Seek(-16, SeekOrigin.End);
            string magic = Encoding.ASCII.GetString(ReadExactly(fs, 16));
            if (magic != Magic)
            {
                throw new Exception("Portable trailer marker missing; rebuild with scripts/build-portable.ps1.");
            }
            long runtimeSize = BitConverter.ToInt64(ReadExactlyAt(fs, len - 24, 8), 0);
            long appSize = BitConverter.ToInt64(ReadExactlyAt(fs, len - 32, 8), 0);
            string runtimeSha = Encoding.ASCII.GetString(ReadExactlyAt(fs, len - 96, 64)).ToLowerInvariant();
            string appSha = Encoding.ASCII.GetString(ReadExactlyAt(fs, len - 160, 64)).ToLowerInvariant();
            int versionLen = BitConverter.ToInt32(ReadExactlyAt(fs, len - 164, 4), 0);
            if (versionLen <= 0 || versionLen > 128 || appSize <= 0 || runtimeSize <= 0)
            {
                throw new Exception("Portable trailer is invalid.");
            }
            long versionStart = len - TrailerFixedLen - versionLen;
            long appOffset = versionStart - runtimeSize - appSize;
            if (appOffset < 0)
            {
                throw new Exception("Portable payload sizes are invalid.");
            }
            string version = Encoding.UTF8.GetString(ReadExactlyAt(fs, versionStart, versionLen));
            return new TrailerInfo
            {
                AppOffset = appOffset,
                RuntimeOffset = appOffset + appSize,
                AppSize = appSize,
                RuntimeSize = runtimeSize,
                Version = version,
                AppSha256 = appSha,
                RuntimeSha256 = runtimeSha,
            };
        }
    }

    static byte[] ReadExactlyAt(FileStream fs, long offset, int count)
    {
        fs.Seek(offset, SeekOrigin.Begin);
        var buf = new byte[count];
        int read = 0;
        while (read < count)
        {
            int n = fs.Read(buf, read, count - read);
            if (n <= 0) throw new Exception("Unexpected end of file while reading portable payload.");
            read += n;
        }
        return buf;
    }

    static string CacheDirectory(string version, string sha)
    {
        string overrideDir = Environment.GetEnvironmentVariable("COLAB_PORTABLE_CACHE_DIR");
        string baseDir;
        if (!string.IsNullOrEmpty(overrideDir))
        {
            baseDir = overrideDir;
        }
        else
        {
            string local = Environment.GetEnvironmentVariable("LOCALAPPDATA");
            if (string.IsNullOrEmpty(local))
            {
                local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            }
            baseDir = Path.Combine(Path.Combine(Path.Combine(local, "colab-dashboard"), "webview2"),
                version + "-" + sha.Substring(0, Math.Min(8, sha.Length)));
        }
        return Path.GetFullPath(baseDir);
    }

    static FileStream AcquireLock(string cacheDir)
    {
        string lockPath = Path.Combine(cacheDir, ".lock");
        var deadline = DateTime.UtcNow.AddSeconds(120);
        while (true)
        {
            try
            {
                return new FileStream(lockPath, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None);
            }
            catch (IOException)
            {
                if (DateTime.UtcNow > deadline)
                {
                    throw new Exception("Timed out waiting for another portable instance to finish extracting.");
                }
                Thread.Sleep(200);
            }
        }
    }

    static bool IsCacheValid(string cacheDir, string lockPath, TrailerInfo info, out string runtimeDir)
    {
        runtimeDir = null;
        if (!File.Exists(lockPath)) return false;
        if (!File.Exists(Path.Combine(cacheDir, AppExeName))) return false;
        try
        {
            string text = File.ReadAllText(lockPath);
            if (text.IndexOf("version=" + info.Version) < 0) return false;
            if (text.IndexOf("sha256=" + info.RuntimeSha256) < 0) return false;
        }
        catch (IOException)
        {
            return false;
        }
        runtimeDir = FindRuntimeDir(cacheDir);
        return runtimeDir != null;
    }

    static void CopyAndHash(string self, long offset, long size, string dest, string expectedSha)
    {
        using (var src = new FileStream(self, FileMode.Open, FileAccess.Read, FileShare.Read))
        using (var dst = new FileStream(dest, FileMode.Create, FileAccess.Write, FileShare.None))
        using (var sha = SHA256.Create())
        {
            src.Seek(offset, SeekOrigin.Begin);
            var buf = new byte[1024 * 1024];
            long remaining = size;
            while (remaining > 0)
            {
                int want = (int)Math.Min(buf.Length, remaining);
                int n = src.Read(buf, 0, want);
                if (n <= 0) throw new Exception("Embedded payload is truncated.");
                dst.Write(buf, 0, n);
                sha.TransformBlock(buf, 0, n, null, 0);
                remaining -= n;
            }
            sha.TransformFinalBlock(new byte[0], 0, 0);
            dst.Flush();
            string hex = ToHex(sha.Hash);
            if (!string.Equals(hex, expectedSha, StringComparison.OrdinalIgnoreCase))
            {
                throw new Exception("Embedded payload checksum mismatch for " + Path.GetFileName(dest) + ".");
            }
        }
    }

    static void ExtractPayload(string self, string cacheDir, TrailerInfo info)
    {
        string appDest = Path.Combine(cacheDir, AppExeName);
        CopyAndHash(self, info.AppOffset, info.AppSize, appDest, info.AppSha256);
        string cab = Path.Combine(cacheDir, ".payload-" + Process.GetCurrentProcess().Id + ".cab");
        try
        {
            CopyAndHash(self, info.RuntimeOffset, info.RuntimeSize, cab, info.RuntimeSha256);
            string expand = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "System32", "expand.exe");
            if (!File.Exists(expand)) expand = "expand.exe";
            var psi = new ProcessStartInfo(expand, "-F:* \"" + cab + "\" \"" + cacheDir + "\"");
            psi.UseShellExecute = false;
            psi.CreateNoWindow = true;
            psi.RedirectStandardOutput = true;
            psi.RedirectStandardError = true;
            using (var proc = Process.Start(psi))
            {
                string stdout = proc.StandardOutput.ReadToEnd();
                string stderr = proc.StandardError.ReadToEnd();
                proc.WaitForExit();
                if (proc.ExitCode != 0)
                {
                    throw new Exception("expand.exe failed (" + proc.ExitCode + "): " + stderr + stdout);
                }
            }
            if (!File.Exists(appDest))
            {
                throw new Exception("Portable payload did not extract " + AppExeName + ".");
            }
        }
        finally
        {
            try { if (File.Exists(cab)) File.Delete(cab); }
            catch { }
        }
    }

    static string ToHex(byte[] bytes)
    {
        var sb = new StringBuilder(bytes.Length * 2);
        for (int i = 0; i < bytes.Length; i++) sb.Append(bytes[i].ToString("x2"));
        return sb.ToString();
    }

    static string FindRuntimeDir(string cacheDir)
    {
        try
        {
            string[] files = Directory.GetFiles(cacheDir, WebViewExeName, SearchOption.AllDirectories);
            if (files.Length == 0) return null;
            Array.Sort(files, StringComparer.OrdinalIgnoreCase);
            return Path.GetDirectoryName(files[0]);
        }
        catch (IOException)
        {
            return null;
        }
        catch (UnauthorizedAccessException)
        {
            return null;
        }
    }

    static void WriteLockFile(string lockPath, TrailerInfo info, string runtimeDir)
    {
        string tmp = lockPath + ".tmp";
        string text = "version=" + info.Version + "\n"
            + "sha256=" + info.RuntimeSha256 + "\n"
            + "runtime=" + Path.GetFileName(runtimeDir) + "\n"
            + "extracted_at=" + DateTime.UtcNow.ToString("o") + "\n";
        File.WriteAllText(tmp, text, new UTF8Encoding(false));
        if (File.Exists(lockPath)) File.Delete(lockPath);
        File.Move(tmp, lockPath);
    }

    static int RunApp(string appExe, string cacheDir, string runtimeDir, System.Collections.Generic.List<string> args)
    {
        var psi = new ProcessStartInfo(appExe, JoinArgs(args));
        psi.UseShellExecute = false;
        psi.WorkingDirectory = cacheDir;
        psi.EnvironmentVariables["WEBVIEW2_BROWSER_EXECUTABLE_FOLDER"] = runtimeDir;
        using (var proc = Process.Start(psi))
        {
            proc.WaitForExit();
            return proc.ExitCode;
        }
    }

    static string JoinArgs(System.Collections.Generic.List<string> args)
    {
        var sb = new StringBuilder();
        for (int i = 0; i < args.Count; i++)
        {
            if (i > 0) sb.Append(' ');
            string a = args[i];
            if (a.Length > 0 && a.IndexOf(' ') < 0 && a.IndexOf('"') < 0)
            {
                sb.Append(a);
            }
            else
            {
                sb.Append('"').Append(a.Replace("\"", "\\\"")).Append('"');
            }
        }
        return sb.ToString();
    }
}
