// Демонстрационная схема. Навигатор, структура и DDL читают одни определения.
const dbms={
 postgresql:['PostgreSQL','5432','postgres'],
 sqlite:['SQLite','',''],
 mysql:['MySQL','3306','root'],
 microsoftsqlserver:['SQL Server','1433','sa'],
 mongodb:['MongoDB','27017','admin'],
 mariadb:['MariaDB','3306','root'],
 redis:['Redis','6379','default']
}
const servers=[
 ['shop_dev','localhost','postgresql'],
 ['local.db','./data/local.db','sqlite'],
 ['storefront','store.example.com','mysql'],
 ['accounting','erp.example.com','microsoftsqlserver'],
 ['events','logs.example.com','mongodb'],
 ['catalog','catalog.example.com','mariadb'],
 ['cache','localhost','redis']
]
const engine=i=>servers[i][2]
const vendor=i=>dbms[engine(i)][0]
const brand=(kind,size=16)=>`<img class="brand ${kind}" src="icons/${kind}.svg" width="${size}" height="${size}" alt="${dbms[kind][0]}">`
const catalog={
 customers:{
  cols:{id:'int4',name:'varchar(255)',email:'varchar(255)',city:'varchar(100)',orders:'int4',created_at:'timestamptz'},
  unique:'email',index:'city',fk:{city:'cities.name'},check:'orders >= 0',trigger:'audit_customers'
 },
 cities:{cols:{name:'varchar(100)',region:'text'},index:'region'},
 orders:{cols:{id:'int4',customer_id:'int4',total:'numeric(12,2)',created_at:'timestamptz'},index:'customer_id',fk:{customer_id:'customers.id'},check:'total >= 0'},
 order_items:{cols:{id:'int4',order_id:'int4',product_id:'int4',quantity:'int4'},index:'order_id',fk:{order_id:'orders.id',product_id:'products.id'},check:'quantity > 0'},
 payments:{cols:{id:'int4',order_id:'int4',amount:'numeric(12,2)'},index:'order_id',fk:{order_id:'orders.id'},check:'amount > 0'},
 products:{cols:{id:'int4',sku:'varchar(64)',name:'text',price:'numeric(12,2)'},unique:'sku',index:'name',check:'price >= 0'}
}
function groups(t){
 const {cols,unique,index,fk={},check,trigger}=catalog[t],pk=Object.keys(cols)[0]
 const incoming=[]
 for(const [name,item] of Object.entries(catalog)){
  for(const [key,dest] of Object.entries(item.fk||{})){
   if(dest.startsWith(t+'.'))incoming.push([name+'.'+key,dest,'fk',name])
  }
 }
 return [
  ['columns','Столбцы','columns',Object.entries(cols).map(([k,v])=>[k,v,k===pk?'key':fk[k]?'fk':v.startsWith('int')?'hash':v==='timestamptz'?'cal':'doc'])],
  ['keys','Ключи','key',[[t+'_pkey','PRIMARY KEY ('+pk+')'],...(unique?[[t+'_'+unique+'_key','UNIQUE ('+unique+')']]:[])]],
  ['indexes','Индексы','index',[[t+'_pkey','UNIQUE · btree ('+pk+')'],...(unique?[[t+'_'+unique+'_key','UNIQUE · btree ('+unique+')']]:[]),['idx_'+t+'_'+index,'btree ('+index+')']]],
  ['fk','Внешние ключи','fk',Object.entries(fk).map(([k,dest])=>[k,dest,'fk',dest.split('.')[0]])],
  ['refs','Входящие связи','refs',incoming],
  ['checks','Ограничения','shield',check?[[t+'_check','CHECK ('+check+')']]:[]],
  ['triggers','Триггеры','bolt',trigger?[[trigger,'AFTER UPDATE · log_change()']]:[]]
 ].filter(g=>g[3].length)
}
function ddl(t){
 const {cols,unique,index,fk={},check,trigger}=catalog[t]
 const fields=Object.entries(cols).map(([k,type],i)=>'    '+k+' '+type+(!i?' PRIMARY KEY':k===unique?' UNIQUE':''))
 for(const [key,dest] of Object.entries(fk)){
  const [tbl,col]=dest.split('.')
  fields.push('    FOREIGN KEY ('+key+') REFERENCES '+tbl+' ('+col+')')
 }
 if(check)fields.push('    CONSTRAINT '+t+'_check CHECK ('+check+')')
 return '<b class="accent">CREATE TABLE</b> public.'+t+' (\n'+fields.join(',\n')+'\n);\n\n<b class="accent">CREATE INDEX</b> idx_'+t+'_'+index+' ON '+t+' ('+index+');'+(trigger?'\n\n<b class="accent">CREATE TRIGGER</b> '+trigger+' AFTER UPDATE ON '+t+'\nFOR EACH ROW EXECUTE FUNCTION log_change();':'')
}
function structure(t){
 const blocks=groups(t)
 return `<div id="metadata" class="scroll grow">
 <div class="breadcrumb flex">${icon('schema')} public ${icon('right')} ${icon('grid')} <b>${t}</b></div>
 ${blocks.map(([id,title,ico,items])=>`<section class="group" id="meta-${id}">
 <h3 class="flex">${icon(ico)}${title}<small>${items.length}</small></h3>
 ${items.map(([name,detail,mark,target])=>`<div class="property">${target?`<button data-a="jump:${target}" title="Открыть ${target}">${id==='fk'?t+'.':''}${name} <span>→</span> ${detail}</button>`:`<span class="flex">${icon(mark||ico)}${name}</span><span>${detail}</span>${id==='columns'?'<small>'+(mark==='key'?'PRIMARY KEY':mark==='fk'?'FOREIGN KEY':catalog[t].unique===name?'UNIQUE':'')+'</small>':''}`}</div>`).join('')}</section>`).join('')}</div>`
}
