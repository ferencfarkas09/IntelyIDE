export interface RepoRoot {
  id: string;
  path: string;
}

/** Which repo a path an agent reported belongs to, and the repo-relative path. `repoId` is undefined when it matches no repo. */
export interface ResolvedPath {
  repoId: string | undefined;
  path: string;
}

const norm = (p: string) => p.replace(/\\/g, "/");

/**
 * Agents report absolute paths (a repo root is a prefix) or paths relative to a repo. An absolute path picks the repo with the longest
 * matching root. A relative one belongs to the first of the run's repos that `exists` it, else to the run's first repo.
 */
export function resolveRepoPath(rawPath: string, runRepoIds: readonly string[], roots: readonly RepoRoot[], exists?: (repoId: string, path: string) => boolean): ResolvedPath {
  const p = norm(rawPath);
  if (p.startsWith("/") || /^[A-Za-z]:\//.test(p)) {
    const root = roots
      .filter((r) => p.startsWith(`${norm(r.path).replace(/\/$/, "")}/`))
      .sort((a, b) => b.path.length - a.path.length)[0];
    return root ? { repoId: root.id, path: p.slice(norm(root.path).replace(/\/$/, "").length + 1) } : { repoId: undefined, path: p };
  }
  const rel = p.replace(/^\.\//, "");
  const repoId = (exists && runRepoIds.find((id) => exists(id, rel))) ?? runRepoIds[0];
  return { repoId, path: rel };
}
