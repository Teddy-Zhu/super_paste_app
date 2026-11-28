import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import { createWindowsZip, extractWindowsZip } from './windows-archive.mjs'

function run(command, args, { env } = {}) {
  const result = spawnSync(command, args, { env, encoding: 'utf8', shell: false })
  if (result.error) throw result.error
  if (result.status !== 0) throw new Error(`${command} failed (${result.status}): ${result.stderr || result.stdout}`)
}

const windowsOnly = { skip: process.platform !== 'win32' }

test('Windows portable ZIP preserves its root, nested resources and literal paths', windowsOnly, () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'super-paste-zip-'))
  try {
    const source = path.join(root, "Super Paste [test] ' $literal")
    mkdirSync(path.join(source, 'resources'), { recursive: true })
    const payload = Buffer.from([0, 1, 127, 128, 255])
    writeFileSync(path.join(source, 'resources', 'onnxruntime.dll'), payload)
    writeFileSync(path.join(source, '.notice'), '许可证')
    const archive = path.join(root, "portable [test] '.zip")
    const destination = path.join(root, 'extracted')
    createWindowsZip(source, archive, run)
    mkdirSync(destination)
    extractWindowsZip(archive, destination, run)
    const extracted = path.join(destination, path.basename(source))
    assert.deepEqual(readFileSync(path.join(extracted, 'resources', 'onnxruntime.dll')), payload)
    assert.equal(readFileSync(path.join(extracted, '.notice'), 'utf8'), '许可证')
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('Windows NuGet ZIP extracts directly into an existing empty destination', windowsOnly, () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'super-paste-nuget-'))
  try {
    const source = path.join(root, 'package')
    mkdirSync(path.join(source, 'runtimes', 'win-x64', 'native'), { recursive: true })
    writeFileSync(path.join(source, 'runtimes', 'win-x64', 'native', 'onnxruntime.dll'), 'runtime')
    const archive = path.join(root, 'runtime.nupkg')
    run('powershell.exe', ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command',
      "$ErrorActionPreference = 'Stop'; Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::CreateFromDirectory($env:ZIP_SOURCE, $env:ZIP_DESTINATION)"], {
      env: { ...process.env, ZIP_SOURCE: source, ZIP_DESTINATION: archive }
    })
    const destination = path.join(root, 'extracted')
    mkdirSync(destination)
    extractWindowsZip(archive, destination, run)
    assert.equal(readFileSync(path.join(destination, 'runtimes', 'win-x64', 'native', 'onnxruntime.dll'), 'utf8'), 'runtime')
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

test('Windows corrupt ZIP fails without reporting successful extraction', windowsOnly, () => {
  const root = mkdtempSync(path.join(os.tmpdir(), 'super-paste-invalid-zip-'))
  try {
    const archive = path.join(root, 'invalid.zip')
    const destination = path.join(root, 'extracted')
    writeFileSync(archive, 'not a ZIP archive')
    assert.throws(() => extractWindowsZip(archive, destination, run), /powershell\.exe failed/)
    assert.equal(existsSync(path.join(destination, 'onnxruntime.dll')), false)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
