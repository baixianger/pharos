/*!
 * Pharos web boot facade — verbatim copy of the queue facade that the
 * DeepSeek Harness web host injects into <head> (DeepSeek Harness 0.2.2-rc.1).
 *
 * Source: @deepseek-ai/dsh-client-modules@0.2.2-rc.1
 *         https://github.com/deepseek-ai/deepseek-harness (MIT)
 * Copyright (c) 2026 DeepSeek. Licensed under the MIT License; see
 * THIRD_PARTY_NOTICES.md and webui/vendor/dsh/LICENSES/.
 *
 * Pharos ships it as an external script because webui/workspace.html keeps a
 * CSP without 'unsafe-inline'.
 */
(()=>{
const pendingQueue=[]
window.__ModuleLoader__={
  mode:"queue",
  pendingQueue,
  load(registration){pendingQueue.push(registration)},
  create(options){
    if(this.mode!=="queue")throw new Error("client-modules: window.__ModuleLoader__.create called after module-system boot")
    const index=pendingQueue.findIndex(registration=>registration.id==="@deepseek-ai/dsh-client-modules")
    const registration=pendingQueue[index]
    if(registration===undefined)throw new Error("client-modules: HTML did not preload @deepseek-ai/dsh-client-modules/client.js")
    pendingQueue.splice(index,1)
    const exports=registration.factory(specifier=>{
      throw new Error('client-modules: @deepseek-ai/dsh-client-modules/client.js requested external "'+specifier+'" before the module system existed')
    })
    if(typeof exports!=="object"||exports===null||typeof exports.createClientModuleSystem!=="function"||typeof exports.apply!=="function"){
      throw new Error("client-modules: @deepseek-ai/dsh-client-modules/client.js did not export the bootstrap module face")
    }
    return exports.createClientModuleSystem(this,{id:registration.id,exports},options)
  }
}
})()