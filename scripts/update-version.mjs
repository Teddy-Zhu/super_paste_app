import { spawn } from 'node:child_process'
import { existsSync, readFileSync, unlinkSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { isProjectVersion, projectRoot, readWorkspaceVersion, replaceWorkspaceVersion } from './project.mjs'

const usage = 'Usage: node scripts/update-version.mjs <patch|minor|major|[v]X.Y.Z[-prerelease]> [--offline]'
const manifestPath = path.join(projectRoot, 'Cargo.toml')
const lockfilePath = path.join(projectRoot, 'Cargo.lock')
const updateLock = path.join(projectRoot, '.version-update.lock')

function nextVersion(current, argument) {
  const component = ['major', 'minor', 'patch'].indexOf(argument)
  if (component === -1) {
    const version = argument.replace(/^v/, '')
    if (!isProjectVersion(version)) throw new Error(`Invalid version: ${argument}`)
    return version
  }

  const parts = current.split('-')[0].split('.').map(BigInt)
  parts[component] += 1n
  parts.fill(0n, component + 1)
  return parts.join('.')
}

function updateCargoLock(offline) {
  const args = ['update', '--workspace']
  if (offline) args.push('--offline')

  return new Promise((resolve, reject) => {
    const child = spawn('cargo', args, { cwd: projectRoot, stdio: 'inherit' })
    let interrupted
    let failure
    const interrupt = signal => {
      interrupted = signal
      child.kill(signal)
    }
    process.on('SIGINT', interrupt)
    process.on('SIGTERM', interrupt)
    child.once('error', error => { failure = error })
    child.once('close', (status, signal) => {
      process.off('SIGINT', interrupt)
      process.off('SIGTERM', interrupt)
      if (status === 0 && !interrupted && !failure) resolve()
      else reject(failure ?? new Error(`Cargo lockfile update failed (${interrupted ?? signal ?? status})`))
    })
  })
}

async function updateVersion(argument, offline) {
  writeFileSync(updateLock, `${process.pid}\n`, { flag: 'wx' })
  try {
    const manifest = readFileSync(manifestPath, 'utf8')
    const current = readWorkspaceVersion(manifest)
    const version = nextVersion(current, argument)
    const lockfile = readFileSync(lockfilePath)
    try {
      if (version !== current) writeFileSync(manifestPath, replaceWorkspaceVersion(manifest, version))
      await updateCargoLock(offline)
    } catch (error) {
      const restoreErrors = []
      for (const [file, original] of [[manifestPath, Buffer.from(manifest)], [lockfilePath, lockfile]]) {
        try {
          if (!existsSync(file) || !readFileSync(file).equals(original)) writeFileSync(file, original)
        } catch (restoreError) { restoreErrors.push(restoreError.message) }
      }
      if (restoreErrors.length) throw new Error(`${error.message}\nRestore failed: ${restoreErrors.join('\n')}`)
      throw error
    }
    console.log(`Version ${current} → ${version}. Release tag v${version}.`)
  } finally {
    unlinkSync(updateLock)
  }
}

try {
  const args = process.argv.slice(2)
  if (args.length === 0 || (args.length === 1 && ['-h', '--help'].includes(args[0]))) {
    console.log(usage)
  } else {
    const [version, option] = args
    if (args.length > 2 || (option !== undefined && option !== '--offline')) throw new Error(usage)
    await updateVersion(version, option === '--offline')
  }
} catch (error) {
  console.error(error.message)
  process.exitCode = 1
}
