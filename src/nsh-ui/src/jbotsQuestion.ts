// Conservative allow-list: only self-contained informational questions may bypass
// the main queue. Anything that refers to work, prior context, or an action stays queued.
export function independentQuestion(raw: string): boolean {
  const text = raw.trim();
  if (!text || text.length > 240 || /[\r\n/@#`]|任务|取消|修改|调整|继续|停止|暂停|工作区|项目|代码|文件|刚才|上面|进度|提醒|安排|执行|运行|设置|创建|删除|发送|后台|甲|乙|丙|之前|这个|那个|它|这份|这些|那些|帮我|请你|记得|不要|别\s/.test(text)) return false;
  if (/^\d+(?:\.\d+)?(?:\s*[+×*÷−-]\s*\d+(?:\.\d+)?)+\s*(?:等于多少|是多少|=)?\s*[?？]?$/.test(text)) return true;
  if (/(?:几点|多长时间|多少分钟|几小时|差多久)/.test(text) &&
      /(?:\d{1,2}[:：]\d{2}|[零一二两三四五六七八九十\d]+点)/.test(text) &&
      /(?:提前|推迟|延后|相隔|出发|出门|到达|间隔|之后|以后)/.test(text) &&
      /[?？]|只回答时间/.test(text)) return true;
  // General knowledge / definition / conversion questions are independent when
  // phrased as a direct question, without references or imperatives (blocked above).
  return /[?？]$/.test(text) && text.length <= 160 &&
    /(?:是什么|什么是|为何|为什么|怎么读|如何读|谁是|何时|哪里|多少|几岁|多大|换算|等于多少)/.test(text);
}
