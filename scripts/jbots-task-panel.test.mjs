import test from 'node:test';
import assert from 'node:assert/strict';
import { taskTitle, compareTasks, taskCounts } from '../src/nsh-ui/src/jbotsTaskPresentation.ts';

const row = (task, status, updatedAt, unread = false) => ({task, status, updatedAt, unread});
test('面板展示业务标题，保留真实产品名与报告内容', () => {
  const task = {task:'worktree', title:'乙修订版：Orca 启动超时防重复执行'};
  assert.equal(taskTitle(task), 'Orca 启动超时防重复执行');
  assert.equal(task.title, '乙修订版：Orca 启动超时防重复执行');
  assert.equal(taskTitle({...task,title:'甲：OpenBitFun 多助理记忆隔离'}), 'OpenBitFun 多助理记忆隔离');
  assert.equal(taskTitle({...task,title:'甲方验收'}), '甲方验收');
});
test('存量纯标签回退到可读任务名', () => {
  assert.equal(taskTitle({title:'乙修订版',task:'orca-worktree'}), 'orca worktree');
});
test('运行优先，异常其次，未读完成先于已读，取消最后，同组按时间及任务名', () => {
  const rows = [row('z','cancelled',99), row('f','completed',80),row('r','running',1),row('u','completed',2,true),row('i','interrupted',3),row('e','failed',4),row('b','running',5),row('a','running',5)];
  assert.deepEqual(rows.sort(compareTasks).map(r=>r.task), ['a','b','r','e','i','u','f','z']);
});
test('折叠统计仅计算可见行，已读和清除后同步', () => {
  const rows = [row('a','running',1),row('b','completed',2,true),row('c','cancelled',3)];
  assert.deepEqual(taskCounts(rows), {running:1,completed:1,cancelled:1,failed:0,interrupted:0,unread:1});
  rows[1].unread = false;
  assert.equal(taskCounts(rows).unread,0);
  assert.equal(taskCounts(rows.slice(0,1)).completed,0);
});
