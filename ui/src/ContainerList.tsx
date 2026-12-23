import { bytes, cores } from './text';
import type { Containers } from './types';

/** Container usage is machine-wide, even when the agent suggests a job. */
export function ContainerList({ data }: { data: Containers }) {
  return (
    <section>
      <h2>机器上的容器</h2>
      {data.status === 'unsupported' && <p>不支持容器统计</p>}
      {data.status === 'failed' && <p className="stale">容器统计读取失败</p>}
      {data.status === 'ready' && (data.count === 0 ? <p>没有容器</p> : (
        <>
          <div className="vitals">
            <strong>共 {data.count} 个容器{data.count > data.items.length && `（按内存列出前 ${data.items.length} 个）`}</strong>
            <span>CPU 合计 {cores(data.cpu)}</span>
            <span>内存合计 {bytes(data.memory)}</span>
          </div>
          <ul>{data.items.map((item, index) => (
            <li className="runner" key={item.id + ':' + index}>
              <div className="vitals">
                <code>{item.id}</code>
                <span>CPU {cores(item.cpu)}</span>
                <span>内存 {bytes(item.memory)}</span>
                <span>进程 {item.processes}</span>
                {item.possible_job && <span className="meta">可能属于当前 job</span>}
              </div>
            </li>
          ))}</ul>
        </>
      ))}
    </section>
  );
}
