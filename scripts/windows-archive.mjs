// Use .NET Framework-compatible overloads directly. Archive module versions inherited
// from PowerShell 7 can call overloads missing from Windows PowerShell's runtime.
function runZipOperation(operation, source, destination, run) {
  const method = operation === 'extract'
    ? '[System.IO.Compression.ZipFile]::ExtractToDirectory($env:SUPER_PASTE_ARCHIVE_SOURCE, $env:SUPER_PASTE_ARCHIVE_DESTINATION)'
    : '[System.IO.Compression.ZipFile]::CreateFromDirectory($env:SUPER_PASTE_ARCHIVE_SOURCE, $env:SUPER_PASTE_ARCHIVE_DESTINATION, [System.IO.Compression.CompressionLevel]::Optimal, $true)'
  run('powershell.exe', [
    '-NoLogo', '-NoProfile', '-NonInteractive', '-Command',
    `$ErrorActionPreference = 'Stop'; Add-Type -AssemblyName System.IO.Compression.FileSystem; ${method}`
  ], {
    // Paths must remain data even when they contain quotes or PowerShell metacharacters.
    env: {
      ...process.env,
      SUPER_PASTE_ARCHIVE_SOURCE: source,
      SUPER_PASTE_ARCHIVE_DESTINATION: destination
    }
  })
}

export function extractWindowsZip(archive, destination, run) {
  runZipOperation('extract', archive, destination, run)
}

export function createWindowsZip(source, destination, run) {
  runZipOperation('create', source, destination, run)
}
