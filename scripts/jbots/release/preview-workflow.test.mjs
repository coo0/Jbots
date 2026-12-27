import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { parse } from 'yaml';

const workflow = name => parse(readFileSync(new URL(`../../../.github/workflows/jbots-${name}.yml`, import.meta.url), 'utf8'));
const preview = workflow('preview');
const { candidate, sign, verify, channel } = preview.jobs;
const trusted = "github.repository == 'coo0/Jbots' && github.ref == 'refs/heads/develop'";
const verification = 'node scripts/jbots/release/preview-catalog.mjs verify verified output';

test('预览支持总构建、显式补签和手动触发，复用只读七包来源验证', () => {
  assert.deepEqual(preview.on.push, { branches: ['develop'], paths: ['products/jbots/preview-channel.txt'] });
  assert.equal(preview.on.workflow_call.inputs.bundle.required, true);
  assert.match(candidate.if, /补签更新目录：/);
  const { inputs } = preview.on.workflow_dispatch;
  assert.equal(inputs.release_id.required, true);
  assert.equal(inputs.sequence.required, true);
  assert.equal(inputs.rollout.default, '0');
  assert.equal(inputs.publish.default, false);
  assert.deepEqual(preview.permissions, { contents: 'read', actions: 'read' });
  assert.deepEqual(preview.env, {
    PUBLIC_RELEASE_ID: "${{ inputs.release_id || 'by-tag' }}", PREVIEW_SEQUENCE: '${{ inputs.sequence || github.run_id }}',
    PREVIEW_ROLLOUT: "${{ inputs.rollout || '100' }}", PREVIEW_PAUSED: '${{ inputs.paused == true }}',
  });
  assert.equal(candidate.uses, './.github/workflows/jbots-update-check.yml');
  assert.deepEqual(candidate.with, { sources: '${{ inputs.sources }}', candidate_only: true });
  assert.equal(candidate.secrets, undefined);
  const check = workflow('update-check');
  assert.equal(check.on.workflow_call.inputs.candidate_only.default, false);
  assert.equal(check.on.workflow_call.outputs.bundle.value, '${{ jobs.candidate.outputs.bundle }}');
  assert.equal(check.jobs.rehearsal.if, 'inputs.candidate_only != true');
  assert.doesNotMatch(JSON.stringify([candidate, sign, verify]), /draft\.mjs|gh release|git push|jbots-release\.yml|secrets: inherit/);
});

test('签名密钥仅在保护环境的单个步骤可用，只归档签名目录', () => {
  for (const job of [candidate, sign, verify]) {
    if (job !== verify) assert(job.if.includes(trusted));
    else assert.match(job.if, /needs.sign.result == 'success'/);
    assert.equal(job.permissions, undefined);
  }
  assert.equal(sign.needs, 'candidate');
  assert.equal(sign.environment, 'jbots-preview-signing');
  const signing = sign.steps.find(step => step.env?.JBOTS_PREVIEW_SECRET_B64);
  assert.deepEqual(signing.env, { JBOTS_PREVIEW_SECRET_B64: '${{ secrets.JBOTS_PREVIEW_SECRET_B64 }}' });
  assert.equal(signing.run, 'node scripts/jbots/release/preview-catalog.mjs sign verified output');
  assert.match(sign.if, /needs.candidate.result == 'success' && !inputs.bundle/);
  assert.equal(preview.on.workflow_call.inputs.catalog.required, true);
  assert.equal(JSON.stringify(preview).match(/secrets\./g).length, 1);
  assert.doesNotMatch(JSON.stringify([sign, verify]), /GH_TOKEN|github\.token/);
  assert.equal(sign.steps.at(-1).with.path.trim(), 'output/preview.json\noutput/desktop.json');
  assert.equal(sign.outputs.catalog, '${{ steps.archive.outputs.artifact-id }}');
  assert.deepEqual(verify.needs, ['candidate', 'sign']);
  assert.equal(verify.environment, undefined);
  assert.equal(verify.steps.at(-1).run, verification);
});

test('按不可变归档编号复验，只有复验成功后的渠道作业可以写入', () => {
  assert.deepEqual(Object.keys(preview.jobs).filter(key => preview.jobs[key].permissions?.contents === 'write'), ['channel']);
  assert(channel.if.includes(trusted));
  assert.match(channel.if, /needs.verify.result == 'success'/);
  assert.match(channel.if, /inputs.publish == true/);
  assert.equal(channel.environment, 'jbots-preview-channel');
  assert.equal(channel.concurrency, 'jbots-preview-channel');
  assert.deepEqual(channel.needs, ['candidate', 'sign', 'verify']);
  for (const job of [sign, verify, channel]) {
    assert.equal(job.steps.find(s => s.uses?.startsWith('actions/checkout')).with['persist-credentials'], false);
    const ids = job.steps.filter(s => s.uses?.startsWith('actions/download-artifact')).map(s => [s.with.path, s.with['artifact-ids']]);
    const expected = [['verified', '${{ inputs.bundle || needs.candidate.outputs.bundle }}']];
    if (job !== sign) expected.push(['output', '${{ inputs.catalog || needs.sign.outputs.catalog }}']);
    assert.deepEqual(ids, expected);
  }
  assert.equal(channel.steps.at(-2).run, verification);
  assert.equal(channel.steps.at(-1).run, 'node scripts/jbots/release/preview-channel.mjs output/preview.json');
  assert.deepEqual(channel.steps.at(-1).env, { GH_TOKEN: '${{ github.token }}' });
  const publish = channel.steps.at(-3);
  assert.equal(publish.if, "inputs.bundle != ''");
  assert.equal(publish.run, 'node ../scripts/jbots/release/draft.mjs ../output/preview.json');
  assert.deepEqual(publish.env, { GH_TOKEN: '${{ github.token }}', PUBLISH_PREVIEW: 'true' });
  assert.match(channel.if, /inputs.bundle != '' && inputs.catalog != '' && github.workflow == 'JBots Build All' && needs.sign.result == 'skipped'/);
  assert.equal(JSON.stringify(preview).match(/github\.token/g).length, 2);
});
