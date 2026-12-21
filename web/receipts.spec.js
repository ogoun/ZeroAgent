import {test, expect} from '@playwright/test';
import {confirmCorrection, finishRequests, stopEvent} from './receipts.js';

test('a late correction resolves only the matching run and command',()=>{
  const feed=['a','b'].map((source,id)=>({id,kind:'accepted',run:1,source,command:'c',pending:true}));
  finishRequests(feed,1);
  expect(feed.every(x=>x.unknown && x.pending)).toBe(true);
  const ack={source:'a',command:'c',status:'applied'};
  confirmCorrection(feed,2,3,ack);
  confirmCorrection(feed,2,4,ack);
  expect(feed).toHaveLength(2);
  expect(feed[0]).toMatchObject({unknown:false,pending:false,state:'Поправка применена'});
  expect(feed[1]).toMatchObject({unknown:true,pending:true});
});

test('a correction restored after restart has one receipt without original text',()=>{
  const feed=[];
  const ack={source:'a',command:'b',status:'pending_safe_point',text:'private'};
  confirmCorrection(feed,2,1,ack);
  expect(feed).toEqual([]);
  for(const id of [2,3])confirmCorrection(feed,2,id,{...ack,status:'rejected'});
  expect(feed).toHaveLength(1);
  expect(feed[0]).toMatchObject({id:2,command:'b',rejected:true,state:'Поправка отклонена'});
  expect(feed[0]).not.toHaveProperty('text');
});

test('only rejection of the current root request unlocks steering',()=>{
  const feed=[];
  const pause={action:'pause',generation:1,command:'1'};
  const cancel={action:'cancel',generation:1,command:'2'};
  let current=stopEvent(feed,1,null,1,'stopping',pause);
  current=stopEvent(feed,1,current,2,'stopping',cancel);
  const reject=(id,request)=>stopEvent(feed,1,current,id,'stop_ack',{...request,status:'rejected'});
  for(const [i,request] of [pause,{...cancel,worker:'sub'},{...cancel,generation:2}].entries()){
    current=reject(3+i,request);
    expect(current).toEqual(cancel);
    expect(feed[1].pending).toBe(true);
  }
  expect(reject(6,cancel)).toBeNull();
  expect(feed[1]).toMatchObject({rejected:true,pending:false});
  expect(stopEvent(feed,1,null,7,'stopping',cancel)).toBeNull();
  expect(feed).toHaveLength(4);
});
