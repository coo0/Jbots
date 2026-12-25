import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { parse } from 'yaml';

const workflow = name => parse(readFileSync(new URL(`../../../.github/workflows/jbots-${name}.yml`, import.meta.url), 'utf8'));
const builds = {
  desktop: /ci-desktop\.mjs package/,
  android: /android\.mjs --stage-ci/,
  fnos: /package-fnos\.sh/,
};
const all = workflow('build-all');

function assertOptIn(trigger) {
  const flag = trigger.inputs.preview_updates;
  assert.equal(flag.type, 'boolean');
  assert.equal(flag.default, false);
}

test('总构建推送预览要求受信入口、精确提交标记和推送前后标记文件变化', () => {
  assert.equal(all.name, 'JBots Build All');
  assert.deepEqual(all.on.push, { branches: ['develop'], paths: ['products/jbots/build-all.txt'] });
  const { check } = all.jobs;
  const [trust, checkout, verify] = check.steps;
  assert.match(trust.run, /test "\$GITHUB_REPOSITORY" = coo0\/Jbots && test "\$GITHUB_REF" = refs\/heads\/develop \|\| exit 1/);
  assert.equal(checkout.if, "github.event_name == 'push' && github.workflow == 'JBots Build All' && !github.event.created && !github.event.deleted && contains(github.event.head_commit.message, '[jbots-preview]')");
  assert.deepEqual(checkout.with, { 'fetch-depth': 0, 'persist-credentials': false });
  assert.equal(verify.if, `steps.${checkout.id}.outcome == 'success'`);
  assert.deepEqual(verify.env, {
    PUSH_BEFORE: '${{ github.event.before }}',
    HEAD_MESSAGE: '${{ github.event.head_commit.message }}',
  });
  assert.match(verify.run, /if \[\[ "\$HEAD_MESSAGE" == \*'\[jbots-preview\]'\* \]\]; then\s+changed=\$\(git diff --name-only "\$PUSH_BEFORE" "\$GITHUB_SHA" -- products\/jbots\/build-all\.txt\)\s+if \[\[ -n "\$changed" \]\]; then\s+echo 'enabled=true' >> "\$GITHUB_OUTPUT"/);
  assert.equal(check.outputs.preview_push, '${{ steps.' + verify.id + '.outputs.enabled }}');
});

test('统一构建只转发明确选择的预览开关，不传给签名或草稿作业', () => {
  assertOptIn(all.on.workflow_dispatch);
  for (const name of Object.keys(builds)) {
    assert.equal(all.jobs[name].needs, 'check');
    assert.equal(all.jobs[name].with.preview_updates, "${{ (github.event_name == 'workflow_dispatch' && inputs.preview_updates == true) || needs.check.outputs.preview_push == 'true' }}");
  }
  assert.equal(all.on.workflow_dispatch.inputs.draft.default, false);
  assert.equal(all.jobs.release.with.draft, "${{ github.event_name == 'workflow_dispatch' && inputs.draft == true }}");
  assert.doesNotMatch(JSON.stringify([all.jobs.sign, all.jobs.release]), /preview_updates|preview_push|JBOTS_PREVIEW_BUILD/);
});

test('三端默认关闭预览，仅接受 develop 手动或受信总构建推送的显式开关', () => {
  for (const [name, command] of Object.entries(builds)) {
    const config = workflow(name);
    assertOptIn(config.on.workflow_call);
    assertOptIn(config.on.workflow_dispatch);
    const steps = config.jobs.package.steps.filter(step => command.test(step.run));
    assert.equal(steps.length, name === 'desktop' ? 2 : 1);
    for (const step of steps) {
      assert.equal(step.env.JBOTS_PREVIEW_BUILD, "${{ inputs.preview_updates == true && github.ref == 'refs/heads/develop' && (github.event_name == 'workflow_dispatch' || (github.event_name == 'push' && github.workflow_ref == 'coo0/Jbots/.github/workflows/jbots-build-all.yml@refs/heads/develop')) && '1' || '0' }}");
    }
    if (name === 'android') {
      assert.match(steps[0].run, /sudo -u .*?env .*?"JBOTS_PREVIEW_BUILD=\$JBOTS_PREVIEW_BUILD".*?android\.mjs --stage-ci/s);
      assert.doesNotMatch(JSON.stringify(config.jobs.sign), /preview_updates|JBOTS_PREVIEW_BUILD/);
    }
  }
});
