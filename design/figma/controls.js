// Local, asset-free vector builder. Every run creates its own page.
async function draw() {
const page=figma.createPage();
await figma.setCurrentPageAsync(page);
page.name="Handheld · Controls";
page.backgrounds=[{type:"SOLID",color:{r:.045,g:.065,b:.08}}];
const fonts=["Regular","Medium","Semi Bold"];
await Promise.all(fonts.map(style=>figma.loadFontAsync({family:"Inter",style})));
function rgb(hex){const n=parseInt(hex,16);return {r:((n>>16)&255)/255,g:((n>>8)&255)/255,b:(n&255)/255}}
function solid(hex,opacity=1){return {type:"SOLID",color:rgb(hex),opacity}}
function ramp(stops,diagonal=false){
 return {type:"GRADIENT_LINEAR",gradientTransform:diagonal?[[.5,.5,0],[-.5,.5,.5]]:[[0,1,0],[-1,0,1]],gradientStops:stops.map((a,i)=>({position:a[0],color:{...rgb(a[1]),a:a[2]===undefined?1:a[2]}}))}
}
function shadow(y,blur,a,inner=false,col="000000",x=0){return {type:inner?"INNER_SHADOW":"DROP_SHADOW",offset:{x,y},radius:blur,color:{...rgb(col),a},blendMode:"NORMAL",visible:true,spread:0}}
function shape(n,p,name,x,y,w,h,r,paint){
 p.appendChild(n);n.name=name;n.resize(w,h);n.x=x;n.y=y;
 if("cornerRadius" in n){n.cornerRadius=r;if(r>0&&r<h/2)n.cornerSmoothing=.76}
 n.fills=paint?[paint]:[];return n
}
const rec=(p,...args)=>shape(figma.createRectangle(),p,...args);
const frame=(p,...args)=>shape(figma.createFrame(),p,...args);
const comp=(...args)=>shape(figma.createComponent(),page,...args);
function txt(p,label,x,y,size,w=1,ink="E6E5E5",center=true){
 const t=figma.createText();p.appendChild(t);t.fontName={family:"Inter",style:fonts[w]};t.fontSize=size;t.name=label;t.characters=label;t.fills=[solid(ink)];t.x=center?x-t.width/2:x;t.y=y-t.height/2;return t
}
function edge(n){n.strokes=[ramp([[0,"E0FAFF",.65],[.34,"9FC2D3",.3],[.73,"111E27",.5],[1,"97B7CC",.3]],true)];n.strokeWeight=1;n.strokeAlign="INSIDE";n.effects=[shadow(6,12,.48),shadow(1.5,2,.17,true,"EFFBFF",1),shadow(-2,4,.28,true)]}
function inst(p,c,x,y,label){
 const n=c.createInstance();p.appendChild(n);n.x=x;n.y=y;
 if(label){n.findOne(l=>l.type=="TEXT").characters=label;n.name=label}
 return n
}
const plate=ramp([[0,"447790",.72],[.42,"173D50",.81],[1,"071B24",.9]],true);
const metal=ramp([[0,"B6C8D1"],[.16,"596D77"],[.66,"13222B"],[1,"03090C"]],true);
const outer=ramp([[0,"364F5D"],[.55,"112732"],[1,"08151B"]],true);
const keys=comp("Control / Face",0,1010,46,46,23,metal);edge(keys);
const face=rec(keys,"Domed cap",2,2,42,42,21,ramp([[0,"647881"],[.39,"34444C"],[.86,"101B21"],[1,"0C1214"]],true));face.effects=[shadow(.6,.65,.4,true,"FFFFFF",.7),shadow(-3,6,.5,true)];
const glyph=txt(keys,"A",23,23,13,2);glyph.textAlignHorizontal="CENTER";glyph.textAutoResize="NONE";glyph.resize(30,16);glyph.x=8;glyph.y=15;glyph.textAlignVertical="CENTER";
const shoulder=comp("Control / Trigger",76,1010,80,38,15,outer);edge(shoulder);
const small=comp("Control / Bumper",184,1010,64,38,14,outer);edge(small);
for(const [c,t] of [[shoulder,"L2"],[small,"L1"]]){
 const cap=txt(c,t,c.width/2,19,11,2);cap.textAutoResize="NONE";cap.resize(c.width,20);cap.textAlignHorizontal="CENTER";cap.textAlignVertical="CENTER";cap.x=0;cap.y=9;
}
const well=comp("Control / Analog stick",275,1010,160,160,34,plate);edge(well);
rec(well,"Machined bezel",16,16,128,128,64,metal);
const recess=rec(well,"Recess",20,20,120,120,60,ramp([[0,"03090C"],[1,"23323A"]],true));recess.effects=[shadow(6,12,.72,true),shadow(-2,3,.1,true,"94B5C6")];
const ticks=figma.createEllipse();well.appendChild(ticks);ticks.resize(103,103);ticks.x=28.5;ticks.y=28.5;ticks.name="Radial marks";ticks.fills=[];ticks.strokes=[solid("A3C7D7",.26)];ticks.dashPattern=[1,4];ticks.strokeWeight=1;
const cap=rec(well,"Knurled rim",47,47,66,66,33,metal);cap.effects=[shadow(8,14,.83),shadow(1,2,.4,true,"FFFFFF",.5)];
const dish=rec(well,"Thumb well",50,50,60,60,30,ramp([[0,"070E13"],[.5,"19272F"],[1,"546B77"]],true));dish.effects=[shadow(4,9,.61,true),shadow(-1,2,.22,true,"D9F5FF")];
const detent=rec(well,"Center",68,68,24,24,12,solid("07121A",.09));detent.effects=[shadow(1,2,.45,true),shadow(-.6,1,.18,true,"DBEAF2")];
const diamond=comp("Control / Action cluster",470,1010,180,180,34,plate);edge(diamond);
for(const [name,x,y] of [["Y",67,16],["X",16,67],["B",118,67],["A",67,118]]) inst(diamond,keys,x,y,name);
const pill=comp("Session / Expanded",690,1010,324,36,18,solid("050C10",.92));edge(pill);
for(let i=0;i<7;i++){const h=[4,8,6,13,7,9,4][i];rec(pill,"Signal "+(i+1),15+i*4,18-h/2,2,h,1,solid("5CC39D"))}
rec(pill,"Authenticated",52,15,6,6,3,solid("42B883"));
txt(pill,"12 ms",82,18,11,1,"5CC39D");txt(pill,"120 FPS",146,18,11);txt(pill,"18.0 Mbps",221,18,11);
for(const i of [111,181,260])rec(pill,"Separator",i,12,1,12,0,solid("FFFFFF",.14));
for(const [name,x,path] of [["Encryption",273,'<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>'],["Open settings",295,'<polyline points="6 9 12 15 18 9"/>']]){
 const icon=figma.createNodeFromSvg('<svg xmlns="http://www.w3.org/2000/svg" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="'+(x==273?'#5CC39D':'#BBBBBB')+'" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">'+path+'</svg>');
 pill.appendChild(icon);icon.x=x;icon.y=11;icon.name=name
}
const handle=comp("Session / Collapsed",690,1080,64,4,2,solid("5CC39D",.85));
const actions={};
for(const [i,width] of [100,152,310].entries()){
 const button=comp("Editor / Action "+width,690,1130+i*52,width,32,10,solid("192023"));
 button.strokes=[solid("30383B")];actions[width]=button;
 const pt=txt(button,"Done",width*.5,16,11);pt.textAutoResize="NONE";pt.textAlignHorizontal="CENTER";pt.textAlignVertical="CENTER";pt.resize(width,32);pt.x=0;pt.y=0;
}
const ranges=[];
for(const [i,label,v] of [[0,"Size   100%",100],[1,"Opacity   100%",180],[2,"Deadzone   12%",43]]){
 const slider=comp("Editor / "+label.split(" ")[0],1050,1010+54*i,314,38,0,null);
 txt(slider,label,56,19,11);rec(slider,"Track",121,17,180,4,2,solid("354448"));rec(slider,"Value",121,17,v,4,2,solid("5CC39D"));rec(slider,"Thumb",114+v,12,14,14,7,solid("F1F1F1"));
 ranges.push(slider);
}
const boards=[];
for(const [idx,name,x,y] of [[0,"01 · Direct touch",0,0],[1,"02 · Battle Mode",970,0],[2,"03 · HUD editor",0,505],[3,"04 · Assign targets",970,505]]){
 const b=frame(page,name,x,y,888,400,0,null);boards.push(b);
 const background=rec(b,"Preview background · Hide for transparent HUD",0,0,888,400,0,ramp([[0,"102530"],[.35,"335C70"],[.62,"1B3946"],[1,"07151D"]],true));background.locked=true;
 const overlay=frame(b,"Controls",0,0,888,400,0,null);
 if(idx>0){
 inst(overlay,shoulder,20,12,"L2");inst(overlay,small,112,12,"L1");inst(overlay,small,712,12,"R1");inst(overlay,shoulder,788,12,"R2");
 inst(overlay,well,24,220);inst(overlay,diamond,684,200);
 }
 if(idx==0)inst(overlay,handle,412,2);else inst(overlay,pill,282,12);
 if(idx<2)continue;
 const panel=frame(overlay,"Layout settings",273,58,342,idx==2?290:214,20,solid("12181B",.96));panel.strokes=[solid("43545B",.66)];panel.effects=[shadow(9,28,.52)];
 function action(label,x,y,selected=false,width=100){
 const btn=inst(panel,actions[width],x,y,label);const t=btn.findOne(l=>l.type=="TEXT");if(selected){btn.fills=[solid("F4F4F4")];t.fills=[solid("111111")]}return btn
 }
 if(idx==2){
 for(const [i,label] of ["Direct touch","Controls","Done","Battle Mode","Minimal","Claw Pro"].entries())action(label,16+i%3*105,15+Math.floor(i/3)*38,i==1||i==3);
 ranges.forEach((range,i)=>inst(panel,range,14,88+i*38));
 action("Bind targets",16,205,false,152);action("Reset targets",174,205,false,152);action("Motion    Refined",16,243,false,310)
 }else{
 txt(panel,"Choose a control, then drag to its game target",171,30,12);
 for(const [i,label] of ["Stick","Y","B","A","X","L2","L1","R1","R2"].entries())action(label,16+i%3*105,53+Math.floor(i/3)*38);
 action("Back to controls",16,167,false,310)
 }
}
for(const b of boards){
  if(b.findAll(n=>n.type=="TEXT").some(n=>n.fontName.family!=="Inter"))throw Error("Inter type check failed");
}
figma.viewport.scrollAndZoomIntoView(boards);
return {boards:boards.map(b=>[b.id,b.name,b.width,b.height]),components:page.children.filter(n=>n.type=="COMPONENT").map(n=>[n.id,n.name])}
}
draw().then(function(result) {
    figma.closePlugin("Created " + result.boards.length + " HUD states");
}).catch(function(error) {
    figma.closePlugin(String(error));
});
