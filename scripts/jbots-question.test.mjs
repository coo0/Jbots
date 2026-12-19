import { test } from 'node:test';
import assert from 'node:assert/strict';
import { independentQuestion } from '../src/nsh-ui/src/jbotsQuestion.ts';

test('standalone questions while dispatching', () => {
  for (const q of ['17 × 23 = ?', '下午三点二十的会，提前四十五分钟出门是几点？只回答时间。', '对了，晚上七点二十五分的电影，我需要提前四十五分钟出门，应该几点出门？只回答时间。', '09:45 推迟20分钟是几点？']) {
    assert.equal(independentQuestion(q), true, q);
  }
});
test('standalone factual questions are independent', () => {
  for (const q of ['光合作用是什么？', '水的沸点是多少？', '为什么天空是蓝色的？', '一英里换算成公里是多少？']) {
    assert.equal(independentQuestion(q), true, q);
  }
});
test('dependent or mixed messages stay ordered', () => {
  for (const q of ['甲保持，乙改两条，丙取消', '取消任务', '下午两点提前半小时提醒我，几点？', '上面那个要提前几点出发？', '继续', '14:35', '1+2\n取消丙', '/btw 1+2', '这个函数是什么？', '帮我创建一个文件？', '它为什么失败？']) {
    assert.equal(independentQuestion(q), false, q);
  }
});
