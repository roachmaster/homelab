// The chart mounts only the agent's tmp subdirectory here. Cargo's registry
// cache lives on a separate, unmounted subdirectory of the workspace PVC.
const fs = require('node:fs');
const path = require('node:path');

const [root, graceSeconds, mode] = process.argv.slice(1);
const grace = Number(graceSeconds);
if (!path.isAbsolute(root) || !Number.isSafeInteger(grace) || grace < 0 ||
    !['--dry-run', '--enforce'].includes(mode)) {
    throw new Error('expected an absolute tmp root, nonnegative grace seconds, and sweep mode');
}
const cutoff = Date.now() - grace * 1000;
const cargoTag = 'Signature: 8a477f597d28d172789f06886806bc55\n' +
    '# This file is a cache directory tag created by cargo.\n';

function isCargoTarget(directory) {
    const marker = path.join(directory, 'CACHEDIR.TAG');
    const compilerInfo = path.join(directory, '.rustc_info.json');
    try {
        const tag = fs.lstatSync(marker);
        return tag.isFile() && tag.size <= 1024 &&
            fs.lstatSync(compilerInfo).isFile() &&
            fs.readFileSync(marker, 'utf8').startsWith(cargoTag);
    } catch (error) {
        if (error.code === 'ENOENT') return false;
        throw error;
    }
}

function isQuiescent(entry, stat) {
    // lstat does not follow symlinks, and rmSync unlinks any symlinks it sees.
    return stat.mtimeMs < cutoff && stat.ctimeMs < cutoff && (!stat.isDirectory() ||
        fs.readdirSync(entry).every(name => {
            const child = path.join(entry, name);
            return isQuiescent(child, fs.lstatSync(child));
        }));
}

function sweep(directory) {
    for (const child of fs.readdirSync(directory, { withFileTypes: true })) {
        if (!child.isDirectory() || ['cargo', 'registry', 'git', '.git'].includes(child.name)) {
            continue;
        }
        const target = path.join(directory, child.name);
        try {
            const stat = fs.lstatSync(target);
            if (!stat.isDirectory()) continue;
            if (!isCargoTarget(target)) {
                sweep(target);
            } else if (isQuiescent(target, stat)) {
                const current = fs.lstatSync(target);
                if (current.ino !== stat.ino || current.dev !== stat.dev ||
                    current.mtimeMs !== stat.mtimeMs || current.ctimeMs !== stat.ctimeMs) {
                    continue;
                }
                if (mode === '--enforce') fs.rmSync(target, { recursive: true, force: true });
                console.log(JSON.stringify({ mode, target }));
            }
        } catch (error) {
            // A writer may have cleaned up its own target during this sweep.
            if (error.code !== 'ENOENT') throw error;
        }
    }
}

sweep(root);
