import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { parse } from 'yaml';

const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const workflow = name => parse(read(`../../../.github/workflows/jbots-${name}.yml`));
const all = workflow('build-all');
const release = workflow('release');

test('更新演练固定来源、独立验包且无发布能力', () => {
  const check = workflow('update-check');
  assert.deepEqual(check.permissions, { contents: 'read', actions: 'read' });
  assert.deepEqual(check.on.push, { branches: ['develop'], paths: ['products/jbots/update-check.txt'] });
  const { candidate, rehearsal } = check.jobs;
  assert.match(candidate.if, /coo0\/Jbots.*refs\/heads\/develop/);
  assert.equal(rehearsal.needs, 'candidate');
  assert.equal(rehearsal.steps.find(s => s.uses?.startsWith('actions/download-artifact')).with['artifact-ids'], '${{ needs.candidate.outputs.bundle }}');
  assert.match(JSON.stringify(candidate), /sources\.py.*bundle\.mjs.*verify-apk\.sh/);
  assert.match(JSON.stringify(rehearsal), /update-catalog\.mjs dry-run.*update-catalog\.mjs verify/);
  assert.doesNotMatch(JSON.stringify(check), /secrets\.|: *"write"|draft\.mjs|git push|gh release|cargo build/);
  assert.equal(rehearsal.steps.at(-1).with.path.trim(), 'rehearsal/preview.json\nrehearsal/desktop.json\nrehearsal/test.pub');
});

test('总入口复用三个独立工作流，自动发布预览，所有构建成功后才能汇总', () => {
  const producers = ['desktop', 'android', 'fnos'];
  for (const name of [...producers, 'release']) {
    const job = all.jobs[name];
    assert.equal(job.uses, `./.github/workflows/jbots-${name}.yml`);
    assert.ok('workflow_call' in workflow(name).on);
    assert.equal(job.secrets, undefined);
    if (name !== 'release') assert.equal(job.needs, 'check');
  }
  assert.deepEqual(all.jobs.release.needs, ['check', ...producers, 'sign']);
  assert.equal(all.on.workflow_dispatch, null);
  assert.deepEqual(all.jobs.release.with, { reuse: '${{ needs.check.outputs.reuse }}' });
  for (const key of ['desktop', 'fnos']) assert.equal(all.jobs[key].if, "needs.check.outputs.reuse == ''");
  assert.equal(all.jobs.android.if, undefined);
  assert.match(all.jobs.release.if, /needs.sign.result == 'success'/);
  assert.match(all.jobs.release.if, /needs.desktop.result == 'skipped' && needs.fnos.result == 'skipped'/);
  assert.match(release.jobs.verify.steps.find(s => s.env?.REUSE).run, /\{desktop:\$pin,fnos:\$pin\}/);
  assert.deepEqual(all.on.push, { branches: ['develop'], paths: ['products/jbots/build-all.txt', 'products/jbots/retry-android.txt'] });
  assert.equal(all.permissions.contents, 'read');
});

test('总入口仅把已验证归档编号交给预览目录工作流，不传密钥', () => {
  const direct = all.jobs['sign-preview'];
  const standalone = workflow('preview').jobs.sign;
  assert.equal(direct.needs, 'release');
  assert.equal(direct.environment, 'jbots-preview-signing');
  assert.deepEqual(direct.permissions, { contents: 'read', actions: 'read' });
  assert.deepEqual(direct.outputs, standalone.outputs);
  const steps = structuredClone(standalone.steps);
  steps.find(step => step.with?.path === 'verified').with['artifact-ids'] = '${{ needs.release.outputs.bundle }}';
  steps.find(step => step.env?.JBOTS_PREVIEW_SECRET_B64).run = 'node scripts/jbots/release/preview-catalog.mjs sign-candidate verified output';
  assert.deepEqual(direct.steps, steps);
  assert.deepEqual(all.jobs.catalog, {
    if: "${{ !cancelled() && needs.release.result == 'success' && needs.sign-preview.result == 'success' }}",
    needs: ['release', 'sign-preview'],
    permissions: { contents: 'write', actions: 'read' },
    uses: './.github/workflows/jbots-preview.yml',
    with: { bundle: '${{ needs.release.outputs.bundle }}', catalog: '${{ needs.sign-preview.outputs.catalog }}' },
  });
  assert.equal(release.on.workflow_call.outputs.bundle.value, '${{ jobs.verify.outputs.bundle }}');
});

test('汇总不重新编译，唯一写作业只能读取本次已验证的归档', () => {
  const { verify, preview } = release.jobs;
  assert.equal(release.permissions.contents, 'read');
  assert.equal(release.on.workflow_dispatch.inputs.draft.default, false);
  assert.equal(preview.steps.at(-1).env.PUBLISH_PREVIEW, undefined);
  assert.equal(verify.permissions, undefined);
  assert.equal(preview.permissions.contents, 'write');
  assert.equal(preview.needs, 'verify');
  assert.deepEqual(release.on.push, { branches: ['develop'], paths: ['products/jbots/release-sources.json'] });
  const reuse = `github.event_name == 'push' && github.workflow == '${release.name}'`;
  assert.equal(verify.steps.find(s => s.env?.REUSE).env.REUSE, '${{ ' + reuse + ' }}');
  assert.equal(preview.if.trim(), `github.repository == 'coo0/Jbots' && github.ref == 'refs/heads/develop' && github.workflow == '${release.name}' && (inputs.draft == true || (github.event_name == 'push' && startsWith(github.event.head_commit.message, '[jbots-draft] ')))`);
  assert.equal(preview.concurrency, workflow('preview').jobs.channel.concurrency);
  assert.equal(verify.outputs.bundle, '${{ steps.archive.outputs.artifact-id }}');
  const download = preview.steps.find(step => step.uses?.startsWith('actions/download-artifact@'));
  assert.equal(download.with['artifact-ids'], '${{ needs.verify.outputs.bundle }}');
  assert.equal(download.with.path, preview.steps.at(-1)['working-directory']);
  assert.doesNotMatch(JSON.stringify(release), /cargo build|package-desktop|android\.mjs|package-fnos|secrets\./);
  const pin = workflow('android').jobs.sign.env.CERT;
  assert.ok(read('verify-apk.sh').includes(`cert=${pin}\n`));
});

test('统一发行归档携带完整包目录，上传前核对目录内九包摘要', () => {
  const { steps } = release.jobs.verify;
  const archive = steps.find(s => s.id === 'archive');
  assert.deepEqual(archive.with.path.trim().split('\n'), ['jbots-release/', 'release-notes.md', 'release-manifest.json']);
  const bundleIndex = steps.findIndex(s => s.run === 'node scripts/jbots/release/bundle.mjs');
  const checksumIndex = steps.findIndex(s => s.run?.includes('(cd jbots-release && sha256sum -c SHA256SUMS)'));
  assert(bundleIndex >= 0 && checksumIndex > bundleIndex && steps.indexOf(archive) > checksumIndex);
  assert.equal(archive.with['if-no-files-found'], 'error');
});

test('总入口只复用无密钥候选构建，顶层独立签名与单端完全一致', () => {
  const android = workflow('android');
  assert.equal(all.jobs.android.with.candidate_only, true);
  assert.equal(android.on.workflow_call.inputs.candidate_only.default, false);
  assert.equal(android.jobs.sign.if, 'inputs.candidate_only != true');
  for (const key of ['version', 'build', 'candidate']) {
    assert.equal(android.on.workflow_call.outputs[key].value, '${{ jobs.package.outputs.' + key + ' }}');
  }
  const { if: condition, ...sign } = android.jobs.sign;
  const expected = JSON.parse(JSON.stringify(sign).replaceAll('needs.package.', 'needs.android.'));
  assert.deepEqual(all.jobs.sign, { ...expected, needs: 'android', defaults: android.defaults });
});
