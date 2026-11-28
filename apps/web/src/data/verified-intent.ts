/** Keep an explicit user action pending until all current authorization checks pass. */
export async function authorizeIntent(signal:AbortSignal,checks:Array<()=>Promise<boolean>>):Promise<boolean>{
 for(const check of checks){if(signal.aborted||!await check()||signal.aborted)return false}
 return true
}
